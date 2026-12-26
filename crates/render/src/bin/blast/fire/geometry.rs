//! Independent translucent layers, prepared from one immutable render frame.
use super::*;
use std::collections::BTreeMap;

pub(super) type Poses = BTreeMap<(usize, Option<usize>, bool), Transform>;
#[derive(Clone, Copy)]
pub(super) struct Input<'a> {
    pub sim: &'a BlastRange,
    pub effects: &'a Effects,
    pub particles: &'a [(&'a Particle, Vec3, f32)],
    pub eye: Vec3,
    pub cam_up: Vec3,
    pub now: f32,
    pub fraction: f32,
    pub poses: &'a Poses,
    pub markers: Option<projectiles::View>,
    pub single: (Option<Vec3>, f32),
    pub first_person_origin: Option<Vec3>,
    pub gpu_vfx_active: bool,
}
pub(super) struct Prepared {
    pub hot: Option<Mesh>,
    pub smoke: Option<Mesh>,
    pub splat: Option<Mesh>,
    pub splat_blend: Option<Mesh>,
}
fn ready(buffer: MeshBuf) -> Option<Mesh> {
    (!buffer.is_empty()).then(|| fire_mesh(buffer))
}
// Keep compact publication for small layers. Large serial smoke/flash meshes
// move their arrays, just like worker-built layers, avoiding a second copy.
fn compact(buffer: MeshBuf) -> Option<Mesh> {
    if buffer.is_empty() {
        return None;
    }
    if buffer.pos.len() >= 4096 {
        return ready(buffer);
    }
    let mut mesh = mesh(&buffer);
    mesh.asset_usage = RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
    Some(mesh)
}

fn push_crossed_frond(
    buf: &mut MeshBuf,
    center: Vec3,
    axis: Vec3,
    right: Vec3,
    normal: Vec3,
    half_len: f32,
    half_w: f32,
    col: [f32; 4],
) {
    let tip_a = center + axis * half_len;
    let tip_b = center - axis * (half_len * 0.82);
    let side_l = center - right * half_w;
    let side_r = center + right * half_w;
    let n = normal.normalize_or(Vec3::Y);
    for (pts, nrm) in [
        ([tip_a, side_r, tip_b, side_l], n),
        ([tip_a, side_l, tip_b, side_r], -n),
    ] {
        let first = buf.pos.len() as u32;
        buf.pos.extend(pts.map(|v| v.to_array()));
        buf.nrm.extend([nrm.to_array(); 4]);
        buf.col.extend([col; 4]);
        buf.idx
            .extend([first, first + 1, first + 2, first, first + 2, first + 3]);
    }
}

/// Crossed tapered conifer needle tufts (3 intersecting pine bough cards, zero sharp cubes).
fn conifer_needle_cluster(buf: &mut MeshBuf, at: Vec3, edge: f32, col: [f32; 4], seed: u32) {
    let half_len = edge * 0.85;
    let half_w = edge * 0.36;
    for i in 0..3 {
        let yaw = (i as f32) * (std::f32::consts::TAU / 3.0) + noise(seed.wrapping_add(i * 13)) * 0.55;
        let tilt = 0.25 + noise(seed.wrapping_add(i * 29 + 5)) * 0.55;
        let axis = Vec3::new(yaw.cos() * tilt.cos(), tilt.sin(), yaw.sin() * tilt.cos())
            .normalize_or(Vec3::X);
        let up = if axis.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
        let right = up.cross(axis).normalize_or(Vec3::Z);
        let normal = axis.cross(right).normalize_or(Vec3::Y);
        let shade = 0.84 + (i as f32) * 0.11;
        let c = [
            (col[0] * shade).clamp(0.0, 1.0),
            (col[1] * shade).clamp(0.0, 1.0),
            (col[2] * shade).clamp(0.0, 1.0),
            col[3],
        ];
        push_crossed_frond(buf, at, axis, right, normal, half_len, half_w, c);
    }
}

/// Tapered bark/timber splinter chip (two crossed elongated splinters, zero cubes).
fn wood_splinter_chip(buf: &mut MeshBuf, at: Vec3, edge: f32, col: [f32; 4], seed: u32) {
    let yaw = noise(seed) * std::f32::consts::TAU;
    let axis = Vec3::new(yaw.cos(), 0.22 * (noise(seed.wrapping_add(3)) - 0.5), yaw.sin())
        .normalize_or(Vec3::X);
    let right = Vec3::Y.cross(axis).normalize_or(Vec3::Z);
    let up = axis.cross(right).normalize_or(Vec3::Y);
    let half_len = edge * 1.15;
    let half_w = edge * 0.22;
    push_crossed_frond(buf, at, axis, right, up, half_len, half_w, col);
    let inner = [
        (col[0] * 1.12).clamp(0.0, 1.0),
        (col[1] * 1.10).clamp(0.0, 1.0),
        (col[2] * 1.05).clamp(0.0, 1.0),
        col[3],
    ];
    push_crossed_frond(buf, at, axis, up, right, half_len * 0.92, half_w * 0.85, inner);
}

/// Green nested charge frames inside the three physical T3 sockets.
/// Everything uses the turret's actual damaged, rotating voxel frame.
fn siege_ports(buf: &mut MeshBuf, unit: &sim_core::blast::RangeUnit, charge: f32) {
    if charge <= 0.0 || unit.authored_template().is_some() {
        return;
    }
    let frame = unit.root_frame(usize::from(unit.body.turret_y));
    let strength = charge * charge * (3.0 - 2.0 * charge);
    // Back, right and left use the same socket turned through 90 degrees.
    for (anchor, side) in [([41, 14, 27], 0), ([55, 14, 42], 1), ([55, 14, 13], 2)] {
        if unit.removed.contains(&anchor)
            || !unit
                .body
                .vol
                .try_get(anchor[0] as usize, anchor[1] as usize, anchor[2] as usize)
        {
            continue;
        }
        let mut quad = |r: f32, t0: f32, t1: f32, y0: f32, y1: f32, colour: [f32; 4]| {
            let position = |t: f32, y: f32| -> [f32; 3] {
                let local = match side {
                    0 => [56.0 - r, y, 28.0 + t],
                    1 => [56.0 + t, y, 28.0 + r],
                    _ => [56.0 + t, y, 28.0 - r],
                };
                let v = frame.world(local.map(|v| fx::Fx::from_ratio((v * 10.0) as i32, 10)));
                [
                    v.x.to_f64_lossy() as f32,
                    v.y.to_f64_lossy() as f32,
                    v.z.to_f64_lossy() as f32,
                ]
            };
            let points = [
                position(t0, y0),
                position(t0, y1),
                position(t1, y1),
                position(t1, y0),
            ];
            let normal = (Vec3::from(points[1]) - Vec3::from(points[0]))
                .cross(Vec3::from(points[2]) - Vec3::from(points[0]))
                .normalize_or_zero();
            let first = buf.pos.len() as u32;
            buf.pos.extend(points);
            buf.nrm.extend([normal.to_array(); 4]);
            buf.col.extend([colour; 4]);
            buf.idx
                .extend([first, first + 1, first + 2, first, first + 2, first + 3]);
        };
        // Thin separated frames leave the dark back and the depth visible.
        for (r, w, h, threshold) in [(16.7, 5.0, 2.0, 0.35), (15.8, 3.6, 1.5, 0.10)] {
            let level = ((strength - threshold) / (1.0 - threshold)).clamp(0.0, 1.0);
            let colour = [
                0.03 + level * 0.3,
                0.9 + level * 3.4,
                0.65 + level * 2.4,
                0.8,
            ];
            let thick = 0.35;
            quad(r, -w, w, 14.0 - h, 14.0 - h + thick, colour);
            quad(r, -w, w, 14.0 + h - thick, 14.0 + h, colour);
            quad(r, -w, -w + thick, 14.0 - h, 14.0 + h, colour);
            quad(r, w - thick, w, 14.0 - h, 14.0 + h, colour);
        }
        quad(
            14.9,
            -1.5,
            1.5,
            13.4,
            14.6,
            [
                0.3 + strength * 1.8,
                2.0 + strength * 7.0,
                1.6 + strength * 5.5,
                0.98,
            ],
        );
    }
    // A smaller, recessed light in the open muzzle accompanies the charge.
    let anchor = [109, 13, 27];
    let (muzzle_body, muzzle_frame, offset) = if unit.articulated_siege() {
        (&unit.body.segments[0].body, unit.muzzle_frame(&unit.pose, unit.turret_delta, unit.turret_pitch), [71, 10, 20])
    } else { (&unit.body, frame, [0, 0, 0]) };
    let local = std::array::from_fn::<_, 3, _>(|a| anchor[a] - offset[a]);
    if !unit.seg_gone.first().copied().unwrap_or(false)
        && muzzle_body.vol.try_get(local[0], local[1], local[2]) {
        let points = [
            [1101, 122, 254],
            [1101, 148, 254],
            [1101, 148, 306],
            [1101, 122, 306],
        ]
        .map(|p| {
            let v = muzzle_frame.world(std::array::from_fn(|a| fx::Fx::from_ratio(p[a] - offset[a] as i32 * 10, 10)));
            [
                v.x.to_f64_lossy() as f32,
                v.y.to_f64_lossy() as f32,
                v.z.to_f64_lossy() as f32,
            ]
        });
        let normal = (Vec3::from(points[1]) - Vec3::from(points[0]))
            .cross(Vec3::from(points[2]) - Vec3::from(points[0]))
            .normalize_or_zero();
        let first = buf.pos.len() as u32;
        buf.pos.extend(points);
        buf.nrm.extend([normal.to_array(); 4]);
        buf.col.extend(
            [[
                0.1 + strength * 0.4,
                0.7 + strength * 2.8,
                0.6 + strength * 2.0,
                0.8,
            ]; 4],
        );
        buf.idx
            .extend([first, first + 1, first + 2, first, first + 2, first + 3]);
    }
}

pub(super) fn prepare(input: Input<'_>, pool: Option<&bevy::tasks::TaskPool>) -> Prepared {
    let particle_smoke = input
        .particles
        .iter()
        .filter(|(p, _, _)| p.smoke && !(input.gpu_vfx_active && is_gpu_vfx_particle(p)))
        .count();
    let particle_splat = input
        .particles
        .iter()
        .filter(|(p, _, _)| {
            matches!(p.motion, Motion::Muzzle { .. })
                || (!p.smoke
                    && matches!(p.contact, Some(ContactKind::Spark | ContactKind::Flash))
                    && !(input.gpu_vfx_active && is_gpu_vfx_particle(p)))
        })
        .count();
    let particle_splat_blend = input
        .particles
        .iter()
        .filter(|(p, _, _)| {
            matches!(p.motion, Motion::Spray | Motion::Track | Motion::Vortex(_))
        })
        .count();
    let mut smoke_count = particle_smoke;
    let particle_hot = input
        .particles
        .iter()
        .filter(|(p, _, _)| !p.smoke && !(input.gpu_vfx_active && is_gpu_vfx_particle(p)))
        .count();
    let hot_count = particle_hot
        + input.effects.reclaim_flights.len()
        + input.effects.tracers.len() * 2
        + input.sim.battle.lasers.len() * 4
        + input.sim.construction_print_traces().len() * 19
        + input.sim.battle.rounds.len()
        + input.effects.heat_spots.len();
    let splat_count = particle_splat
        + particle_splat_blend
        + input.effects.tracers.len()
        + (input.sim.battle.lasers.len() + input.sim.battle.walker_lasers.len()) * 5
        + input.sim.construction_print_traces().len() * 6
        + input.sim.battle.rounds.len();
    // Observed nuclear ground shock fronts remain on CPU; the mushroom cloud
    // itself is raymarched on GPU by `render::nuclear_volume`.
    for f in &input.effects.nuclear_fronts {
        let age = (input.now - f.born).max(0.0);
        if age < nuclear::LIFE {
            smoke_count += 64;
        }
    }
    if let Some(pool) = pool.filter(|p| {
        p.thread_num() >= 2
            && smoke_count + splat_count >= 32
            && hot_count >= 32
            && smoke_count + hot_count + splat_count >= 256
    }) {
        let (mut hot_mesh, mut smoke_mesh, mut splat_mesh, mut splat_blend_mesh) =
            (None, None, None, None);
        let results = pool.scope(|scope| {
            scope.spawn(async move { (0u8, ready(smoke_with_pool(input, Some(pool)))) });
            scope.spawn(async move { (1u8, ready(splat(input))) });
            scope.spawn(async move { (2u8, ready(splat_blend(input))) });
            hot_mesh = ready(hot(input));
        });
        for (tag, m) in results {
            match tag {
                0 => smoke_mesh = m,
                1 => splat_mesh = m,
                _ => splat_blend_mesh = m,
            }
        }
        Prepared {
            hot: hot_mesh,
            smoke: smoke_mesh,
            splat: splat_mesh,
            splat_blend: splat_blend_mesh,
        }
    } else {
        Prepared {
            hot: compact(hot(input)),
            smoke: compact(smoke_with_pool(input, pool)),
            splat: compact(splat(input)),
            splat_blend: compact(splat_blend(input)),
        }
    }
}
/// Emissive cubic bloom, bounded to the visible ray. The translucent outer
/// blocks suggest hot-air shimmer without a full-screen refraction pass.
fn laser_emission(buf: &mut MeshBuf, from: Vec3, to: Vec3, hit: bool, scale: f32, now: f32) {
    let axis = (to - from).normalize_or(Vec3::X);
    let pulse = 0.88 + 0.12 * (now * 17.0).sin();
    let origin = from + axis * (0.8 * scale);
    cube(buf, origin, 2.4 * scale * pulse, [8.0, 0.55, 0.18, 0.9]);
    cube(buf, origin, 5.0 * scale, [2.0, 0.08, 0.03, 0.12]);
    if !hit {
        return;
    }
    let at = to - axis * (0.25 * scale);
    cube(buf, at, 3.2 * scale * pulse, [11.0, 3.0, 0.55, 0.95]);
    cube(buf, at, 7.0 * scale, [2.8, 0.2, 0.035, 0.16]);
    let side = axis.any_orthonormal_vector();
    let up = axis.cross(side).normalize_or_zero();
    for vector in [side, -side, up, -up] {
        beam(
            buf,
            at - axis * (0.4 * scale),
            at + vector * (4.0 * scale) - axis * (1.5 * scale),
            0.35 * scale,
            [7.5, 1.5, 0.2, 0.65],
        );
    }
}

/// One bounded, batched printer effect, driven by material actually placed.
/// Cubic light and travelling voxels suit the voxel world without dynamic
/// point lights, persistent particle entities or a screen-space pass.
fn construction_emission(buf: &mut MeshBuf, from: Vec3, to: Vec3, now: f32, seed: u32) {
    let delta = to - from;
    if delta.length_squared() < 0.01 { return; }
    let axis = delta.normalize();
    let side = axis.any_orthonormal_vector();
    let up = axis.cross(side).normalize_or_zero();
    let pulse = 0.88 + 0.12 * (now * 8.0 + seed as f32).sin();
    beam(buf, from, to, 5.0, [2.0, 0.38, 0.025, 0.07]);
    beam(buf, from, to, 1.6, [5.0, 1.6, 0.16, 0.28]);
    beam(buf, from, to, 0.45, [10.0, 5.8, 1.9, 0.92]);
    cube(buf, from, 3.2 * pulse, [8.0, 2.4, 0.20, 0.8]);
    cube(buf, from, 6.0, [2.0, 0.40, 0.035, 0.12]);
    cube(buf, to, 3.0 * pulse, [10.0, 5.0, 1.2, 0.9]);
    cube(buf, to, 6.0, [2.5, 0.65, 0.07, 0.13]);
    for i in 0..6u32 {
        let t = (now * 0.8 + i as f32 / 6.0 + noise(seed) * 0.15).fract();
        let at = from.lerp(to, t);
        cube(buf, at, 0.7 + 0.5 * t, [8.0, 3.3, 0.5, 0.75]);
        let phase = (now * 1.4 + noise(seed.wrapping_add(i * 19 + 1))).fract();
        let angle = i as f32 * std::f32::consts::TAU / 6.0;
        let spread = 1.5 + phase * 5.0;
        let spark = to + (side * angle.cos() + up * angle.sin()) * spread
            - axis * phase * 2.5;
        cube(buf, spark, 1.0 - phase * 0.55, [7.0, 2.5, 0.25, (1.0 - phase) * 0.7]);
    }
}

fn walker_laser_emission(buf: &mut MeshBuf, from: Vec3, to: Vec3, hit: bool, scale: f32, now: f32) {
    let axis = (to - from).normalize_or(Vec3::X);
    let pulse = 0.88 + 0.12 * (now * 17.0).sin();
    let origin = from + axis * (0.8 * scale);
    cube(buf, origin, 2.4 * scale * pulse, [0.35, 2.4, 8.0, 0.9]);
    cube(buf, origin, 5.0 * scale, [0.04, 0.35, 2.0, 0.14]);
    if !hit {
        return;
    }
    let at = to - axis * (0.25 * scale);
    cube(buf, at, 3.2 * scale * pulse, [0.55, 4.0, 11.0, 0.95]);
    cube(buf, at, 7.0 * scale, [0.08, 0.5, 2.8, 0.16]);
    let side = axis.any_orthonormal_vector();
    let up = axis.cross(side).normalize_or_zero();
    for vector in [side, -side, up, -up] {
        beam(
            buf,
            at - axis * (0.4 * scale),
            at + vector * (4.0 * scale) - axis * (1.5 * scale),
            0.35 * scale,
            [0.2, 1.8, 7.5, 0.65],
        );
    }
}

fn razlom_wave_emission(
    buf: &mut MeshBuf,
    from: Vec3,
    to: Vec3,
    hit: bool,
    scale: f32,
    serial: u32,
    now: f32,
) {
    let direction = to - from;
    let axis = direction.normalize_or(Vec3::X);
    let side = axis.cross(Vec3::Y).normalize_or(Vec3::Z);
    let up = side.cross(axis).normalize_or(Vec3::Y);
    let phase = serial as f32 * 0.37 + now * 8.0;
    for lane in [-1.0, 0.0, 1.0] {
        let offset = up * (lane * 4.0 * scale);
        beam(
            buf,
            from + offset,
            to + offset,
            2.2 * scale,
            [0.08, 1.8, 7.0, 0.42],
        );
    }
    for i in 0..6 {
        let t = i as f32 / 5.0;
        let at = from.lerp(to, t) + side * ((t * 6.0 + phase).sin() * 1.8 * scale);
        cube(buf, at, (1.6 + t * 1.2) * scale, [0.25, 3.0, 10.0, 0.72]);
    }
    if hit {
        let at = to - axis * (0.25 * scale);
        cube(buf, at, 4.0 * scale, [0.55, 5.0, 12.0, 0.9]);
        for i in 0..8 {
            let angle = i as f32 * std::f32::consts::TAU / 8.0 + phase;
            let spread = 3.0 + (i % 3) as f32;
            let offset = (side * angle.cos() + up * angle.sin()) * spread * scale
                + axis * (i as f32 * 0.35 * scale);
            cube(buf, at + offset, 1.2 * scale, [4.0, 1.2, 0.2, 0.55]);
        }
    }
}

fn hot(input: Input<'_>) -> MeshBuf {
    let Input {
        sim,
        effects: fx,
        particles,
        eye,
        cam_up,
        now,
        fraction,
        poses,
        markers,
        single,
        first_person_origin,
        gpu_vfx_active,
    } = input;
    let mut hot = MeshBuf::default();
    for trace in sim.construction_print_traces() {
        if let Some(from) = sim.commander_tool_tip(trace.actor) {
            construction_emission(&mut hot, point(from), point(trace.impact), now, trace.actor as u32);
        }
    }
    // A paid batch rises out of the dock during the real loading phase.
    for (id, unit) in sim.units.iter().enumerate() {
        let Some(sim_core::blast::economy::construction::Leg::Loading(left)) = sim.drone_leg(id) else { continue; };
        let p = Vec3::from(unit.motion.pos.map(|v| v.to_f64_lossy() as f32));
        let progress = (8.0 - left as f32 + fraction).clamp(0.0, 8.0) / 8.0;
        let load = p + Vec3::Y * (1.0 + progress * 7.0);
        cube(&mut hot, load, 3.0, [2.0, 0.9, 0.12, 0.9]);
        for i in 0..4 {
            let angle = now * 4.0 + i as f32 * std::f32::consts::FRAC_PI_2;
            let spark = load + Vec3::new(angle.cos() * 4.0, (i as f32 - 1.5) * 1.2, angle.sin() * 4.0);
            cube(&mut hot, spark, 0.8, [3.0, 1.2, 0.12, 0.65]);
        }
    }
    for flight in &fx.reclaim_flights {
        let t = ((now - flight.born) / RECLAIM_FLIGHT_LIFE).clamp(0.0, 1.0);
        let Some(unit) = sim.units.get(flight.crawler) else {
            continue;
        };
        let hold = if unit.kind == RangeUnitKind::Crawler {
            unit.crawler_hold_local()
        } else {
            [180, 20, 56]
        };
        let end = Vec3::from(unit.world_pos(hold).map(|v| v as f32));
        let arc = (std::f32::consts::PI * t).sin();
        let jitter = Vec3::new(
            noise(flight.seed) - 0.5,
            0.0,
            noise(flight.seed.wrapping_add(17)) - 0.5,
        );
        let mouth = if unit.kind == RangeUnitKind::Crawler {
            Vec3::from(unit.world_pos(unit.crawler_drill_tip()).map(|v| v as f32))
        } else { end };
        let at = if t < 0.7 {
            flight.from.lerp(mouth, smooth01(t / 0.7))
        } else {
            mouth.lerp(end, smooth01((t - 0.7) / 0.3))
        } + Vec3::Y * arc * 6.0 + jitter * arc * 3.0;
        let mut colour = fragments::material_colour(flight.material);
        colour[3] = (1.0 - smooth01((t - 0.80) / 0.20)).max(0.0);
        cube(
            &mut hot,
            at,
            1.2 + noise(flight.seed.wrapping_add(3)) * 1.2,
            colour,
        );
    }
    if sim.battle_mode() {
        let tick = timeline::ticks(sim.tick, fraction);
        for (id, unit) in sim.units.iter().enumerate() {
            if unit.kind != RangeUnitKind::ArtilleryTurretT3
                || !unit.status.alive
                || !unit.status.weapon
            {
                continue;
            }
            let Some(deadline) = sim.battle_charge(id) else {
                continue;
            };
            let duration = sim.battle.config(BattleWeapon::Siege).charge_ticks.max(1) as f32;
            let charge = (1.0 - (deadline as f32 - tick) / duration).clamp(0.0, 1.0);
            siege_ports(&mut hot, unit, charge);
        }
    } else if sim.gun.kind == RangeUnitKind::ArtilleryTurretT3
        && sim.gun.status.alive
        && sim.gun.status.weapon
        && sim.fire_tick != u32::MAX
        && sim.fire_tick >= sim.tick
    {
        let duration = sim.config.charge_ticks.max(1) as f32;
        let charge = (1.0
            - (sim.fire_tick as f32 - timeline::ticks(sim.tick, fraction)) / duration)
            .clamp(0.0, 1.0);
        siege_ports(&mut hot, &sim.gun, charge);
    }
    nuclear::append(&mut hot, fx, now, false);
    for trace in &sim.battle.lasers {
        let from = point(trace.from);
        let to = point(trace.to);
        beam(&mut hot, from, to, 10.0, [1.8, 0.025, 0.018, 0.09]);
        beam(&mut hot, from, to, 4.8, [5.0, 0.12, 0.04, 0.30]);
        beam(&mut hot, from, to, 1.9, [12.0, 2.8, 0.8, 0.95]);
        laser_emission(&mut hot, from, to, trace.hit, 2.0, now);
    }
    for trace in &sim.battle.walker_lasers {
        let from = point(trace.from);
        let to = point(trace.to);
        beam(&mut hot, from, to, 10.0, [0.02, 0.08, 1.8, 0.09]);
        beam(&mut hot, from, to, 4.8, [0.08, 0.55, 5.0, 0.30]);
        beam(&mut hot, from, to, 1.9, [0.45, 2.2, 12.0, 0.95]);
        walker_laser_emission(&mut hot, from, to, trace.hit, 2.0, now);
    }
    for front in sim.battle.razlom_lasers.chunks_exact(7) {
        let fade = (front[3].strength.to_f64_lossy() as f32).clamp(0.0, 1.0);
        let color = |mut rgba: [f32; 4]| {
            rgba[3] *= fade * fade;
            rgba
        };
        for trace in front {
            let from = point(trace.from);
            let to = point(trace.to);
            beam(
                &mut hot,
                from,
                to,
                30.0,
                color([0.01, 0.65, 0.75, 0.12]),
            );
            beam(
                &mut hot,
                from,
                to,
                12.0,
                color([0.02, 2.4, 2.8, 0.36]),
            );
            beam(
                &mut hot,
                from,
                to,
                4.0,
                color([0.55, 9.0, 10.0, 0.96]),
            );
            razlom_wave_emission(&mut hot, from, to, trace.hit, 2.0 * fade, trace.serial, now);
            if trace.hit {
                cube(&mut hot, to, 6.0 * fade, color([0.3, 5.0, 6.0, 0.75]));
            }
        }
        // Each shot owns seven channels. Joining the first and last channels
        // of all live shots connected unrelated waves into a giant light wall.
        let first = &front[0];
        let last = &front[6];
        let left = point(first.from);
        let right = point(last.from);
        beam(
            &mut hot,
            left,
            right,
            12.0,
            color([0.08, 3.0, 3.6, 0.42]),
        );
        beam(
            &mut hot,
            left,
            right,
            3.0,
            color([0.65, 10.0, 12.0, 0.96]),
        );
        beam(
            &mut hot,
            left,
            point(first.to),
            5.0 * fade,
            color([0.08, 2.0, 2.8, 0.30]),
        );
        beam(
            &mut hot,
            right,
            point(last.to),
            5.0 * fade,
            color([0.08, 2.0, 2.8, 0.30]),
        );
    }
    for trace in &sim.battle.lightning {
        let from = point(trace.from);
        let to = point(trace.to);
        let direction = to - from;
        let mut side = direction.cross(Vec3::Y).normalize_or_zero();
        if side.length_squared() < 0.01 {
            side = Vec3::X;
        }
        let up = side
            .cross(direction.normalize_or_zero())
            .normalize_or_zero();
        let bend = (direction.length() * 0.035).clamp(3.0, 18.0);
        let mut previous = from;
        for i in 1..=16 {
            let t = i as f32 / 16.0;
            let mut seed = trace
                .serial
                .wrapping_mul(747796405)
                .wrapping_add((i as u32).wrapping_mul(2891336453));
            seed ^= seed >> 16;
            seed = seed.wrapping_mul(2246822519);
            seed ^= seed >> 13;
            let a = ((seed >> 8) & 255) as f32 / 127.5 - 1.0;
            let b = ((seed >> 24) & 255) as f32 / 127.5 - 1.0;
            let offset = if i == 16 {
                Vec3::ZERO
            } else {
                (side * a + up * b) * bend * (std::f32::consts::PI * t).sin().sqrt()
            };
            let next = from.lerp(to, t) + offset;
            beam(&mut hot, previous, next, 3.5, [0.08, 1.2, 5.0, 0.19]);
            beam(&mut hot, previous, next, 0.8, [2.0, 5.5, 10.0, 0.98]);
            if i == 5 || i == 10 || i == 13 {
                let fork = next + (side * b - up * a) * bend * 0.8 + direction * 0.07;
                let elbow = next.lerp(fork, 0.55) + side * a * bend * 0.35;
                beam(&mut hot, next, elbow, 0.7, [0.8, 3.6, 8.0, 0.8]);
                beam(&mut hot, elbow, fork, 0.35, [0.5, 2.6, 7.0, 0.55]);
            }
            previous = next;
        }
        if trace.hit {
            cube(&mut hot, to, 2.0, [1.2, 4.5, 9.0, 0.8]);
        }
    }
    if sim.config.delivery == Delivery::Laser && !sim.battle_mode() {
        for trace in &sim.streams.traces {
            // Retain the authoritative hit; only attach the visible near end
            // to the current camera-local nozzle between fixed ticks.
            let from = first_person_origin.unwrap_or_else(|| point(trace.from));
            let to = point(trace.to);
            let size = if first_person_origin.is_some() {
                0.35
            } else if sim.gun.kind == RangeUnitKind::Spider {
                3.0
            } else {
                1.0
            };
            let heat_width = (sim.streams.tuning.laser.heat_radius as f32 * 2.0).min(
                if first_person_origin.is_some() {
                    1.2
                } else {
                    f32::INFINITY
                },
            );
            if heat_width > 0.0 {
                beam(&mut hot, from, to, heat_width, [1.6, 0.035, 0.012, 0.055]);
            }
            beam(&mut hot, from, to, 2.4 * size, [2.8, 0.06, 0.025, 0.18]);
            beam(&mut hot, from, to, 0.65 * size, [7.0, 0.36, 0.25, 0.92]);
            laser_emission(&mut hot, from, to, trace.hit, size, now);
        }
    }
    if sim.config.delivery == Delivery::MachineGun || sim.battle_mode() {
        for tracer in &fx.tracers {
            let fade = (1.0 - (now - tracer.born) / TRACER_LIFE).clamp(0.0, 1.0);
            // The short streak remains visible across render frames. Its head
            // never passes the last physical bullet position.
            beam(
                &mut hot,
                tracer.tail,
                tracer.head,
                1.1,
                [3.8, 2.0, 0.28, 0.58 * fade],
            );
            beam(
                &mut hot,
                tracer.tail.lerp(tracer.head, 0.18),
                tracer.head,
                0.48,
                [7.0, 4.3, 0.85, 0.95 * fade],
            );
        }
    }
    if sim.battle_mode() {
        let point = |p: [fx::Fx; 3]| Vec3::from(p.map(|v| v.to_f64_lossy() as f32));
        for r in sim.battle.rounds.iter().filter(|r| {
            matches!(
                r.weapon,
                BattleWeapon::Blast
                    | BattleWeapon::Kinetic
                    | BattleWeapon::Canister
                    | BattleWeapon::Siege
                    | BattleWeapon::Nuclear
            )
        }) {
            let t = fraction;
            let at = point(r.previous).lerp(point(r.pos), t);
            if r.weapon == BattleWeapon::Nuclear {
                let axis = (point(r.pos) - point(r.previous)).normalize_or(Vec3::Y);
                beam(&mut hot, at - axis * 18.0, at, 4.5, [1.4, 1.4, 1.3, 1.0]);
                cube(&mut hot, at, 5.0, [3.0, 0.4, 0.08, 1.0]);
                beam(
                    &mut hot,
                    at - axis * 32.0,
                    at - axis * 18.0,
                    3.0,
                    [7.0, 2.4, 0.25, 0.85],
                );
                continue;
            }
            if matches!(r.weapon, BattleWeapon::Canister | BattleWeapon::Siege) {
                let direction = (point(r.pos) - point(r.previous)).normalize_or_zero();
                beam(
                    &mut hot,
                    at - direction * 7.0,
                    at,
                    0.55,
                    [5.0, 2.7, 0.38, 0.85],
                );
            }
            cube(
                &mut hot,
                at,
                if matches!(r.weapon, BattleWeapon::Canister | BattleWeapon::Siege) {
                    if r.weapon == BattleWeapon::Siege {
                        3.2
                    } else {
                        2.1
                    }
                } else {
                    2.0
                },
                [6.0, 3.2, 0.55, 1.0],
            );
        }
    }
    for &(p, at, t) in particles.iter().filter(|(p, _, _)| !p.smoke) {
        if gpu_vfx_active && is_gpu_vfx_particle(p) {
            continue;
        }
        if p.burst_flash {
            blast_flash(&mut hot, at, eye, cam_up, p, t, fx.timeline.first_after);
            continue;
        }
        if let Some(kind) = p.contact {
            let col = contact_colour(kind, t);
            if kind == ContactKind::Chip {
                let start = hot.pos.len();
                cube(&mut hot, at, p.edge, col);
                let age = (now - p.born).max(0.0);
                let rotation = Quat::from_rotation_y(age * (6.0 + noise(p.seed) * 13.0))
                    * Quat::from_rotation_x(age * (5.0 + noise(p.seed.wrapping_add(9)) * 11.0));
                for p in &mut hot.pos[start..] {
                    *p = (at + rotation * (Vec3::from(*p) - at)).to_array();
                }
                for n in &mut hot.nrm[start..] {
                    *n = (rotation * Vec3::from(*n)).to_array();
                }
            }
            continue;
        }
        let col = flame_colour(p, t, now);
        let edge = p.edge * (0.9 + (t * 3.0).sin() * 0.1) * (1.0 - t * 0.55);
        if p.stream {
            // A flame packet travels as a ragged tongue. Extend its
            // cuboid behind the current position so the ribbon joins up
            // without painting beyond the latest contact point.
            let axis = p.velocity.normalize_or_zero();
            beam(
                &mut hot,
                at - axis * edge * (2.1 - t * 0.7),
                at,
                edge * 0.72,
                col,
            );
        } else if p.burst_flame {
            let phase = noise(p.seed) * 6.283 + t * 4.2;
            let lean = p.velocity.normalize_or_zero() * 0.32;
            soft_billows(
                &mut hot,
                at,
                eye,
                cam_up,
                Vec2::new(0.62 - 0.22 * t, 1.42) * edge,
                lean,
                col,
                phase,
            );
        } else {
            let phase = noise(p.seed) * std::f32::consts::TAU + t * 3.2;
            let lean = Vec3::new(phase.sin(), 0.0, phase.cos()) * 0.38;
            let tongue = Vec2::new(0.46 - 0.16 * t, 1.38 + 0.22 * phase.sin());
            soft_billows(&mut hot, at, eye, cam_up, tongue * edge, lean, col, phase);
        }
    }
    // Hot metal radiates at its surviving cells. Only the combustion pass
    // knows whether there is fuel for sustained flame above a wreck.
    for &(cell, heat) in &fx.heat_spots {
        let id = usize::from(cell.unit);
        let seg = cell.part.checked_sub(1).map(usize::from);
        let turret = seg.map_or(cell.at[1] >= sim.units[id].body.turret_y, |i| {
            sim.units[id].body.segments[i].attach.turret
        });
        let Some(tr) = poses.get(&(id, seg, turret)) else {
            continue;
        };
        let Some(body) = cell.body(&sim.units) else {
            continue;
        };
        let level = (heat as f32 / sim.thermal_tuning.glow as f32 - 1.0).clamp(0.0, 3.0);
        let unit = &sim.units[id];
        let pivot = if let Some(seg) = seg {
            render::model::pivot_centre(&unit.body.segments[seg].attach)
        } else {
            render::model::root_centre(body)
        };
        let local = (Vec3::from(cell.at.map(|v| v as f32)) + Vec3::splat(0.5) - Vec3::from(pivot))
            * (body.mm as f32 / voxel::unit::WORLD_MM as f32);
        let centre = tr.translation + tr.rotation * local;
        let start = hot.pos.len();
        cube(
            &mut hot,
            centre,
            body.mm as f32 / voxel::unit::WORLD_MM as f32 * 1.06,
            [0.8 + level * 1.4, 0.025 + level * 0.12, 0.006, 0.65],
        );
        let rotation = tr.rotation;
        for p in &mut hot.pos[start..] {
            *p = (centre + rotation * (Vec3::from(*p) - centre)).to_array();
        }
        for n in &mut hot.nrm[start..] {
            *n = (rotation * Vec3::from(*n)).to_array();
        }
    }
    if let Some(view) = markers {
        projectiles::append(&mut hot, sim, view, fraction, single);
    }
    hot
}

fn blast_flash(
    buf: &mut MeshBuf,
    at: Vec3,
    eye: Vec3,
    cam_up: Vec3,
    p: &Particle,
    t: f32,
    previous: f32,
) {
    let age = t * p.life;
    let r = p.edge * (0.36 + 1.50 * (1.0 - (-18.0 * age).exp()));
    let to_eye = (eye - at).normalize_or(Vec3::Y);
    let centre = at + Vec3::Y * r * (0.38 + 0.36 * t) + to_eye * (r * 0.22);
    let fade = 1.0 - smooth01(t);
    let phase = noise(p.seed) * 6.283 + t * 2.7;
    let start_v = buf.pos.len();
    // The short exposure may fall wholly between two presented samples.
    if age < 0.014 || (previous <= p.born && age < 0.11) {
        soft_billows(
            buf,
            centre,
            eye,
            cam_up,
            Vec2::new(0.83, 0.69) * p.edge,
            Vec3::ZERO,
            [22.0, 17.0, 9.0, 0.88],
            phase,
        );
    }
    let body = Vec3::new(7.5, 2.4, 0.14).lerp(Vec3::new(3.2, 0.32, 0.012), t);
    soft_billows(
        buf,
        centre,
        eye,
        cam_up,
        Vec2::new(r, 0.93 * r),
        Vec3::ZERO,
        body.extend(0.78 * fade).to_array(),
        phase,
    );
    for i in 0..8 {
        let a = i as f32 * 2.39996 + phase * 0.19;
        let n = noise(p.seed.wrapping_add(i * 11));
        let offset = Vec3::new(a.cos(), n * 1.1 - 0.12, a.sin())
            * r
            * (0.44 + 0.17 * (a * 3.0 + phase).sin());
        let col = Vec3::new(5.2, 0.95, 0.045).lerp(Vec3::new(1.7, 0.15, 0.006), t + n * 0.16);
        soft_billows(
            buf,
            centre + offset,
            eye,
            cam_up,
            Vec2::new(0.62, 0.73) * r * (0.67 + n * 0.55),
            offset.normalize_or_zero() * 0.18,
            col.extend(fade * 0.67).to_array(),
            phase + a,
        );
    }
    // Feather lower fireball skirt as it meets the ground plane so depth
    // intersection never slices a razor-sharp horizontal polygon cut.
    let floor_y = at.y + 0.12;
    let feather = (r * 0.42).max(0.8);
    for (pos, col) in buf.pos[start_v..].iter_mut().zip(&mut buf.col[start_v..]) {
        col[3] *= smooth01((pos[1] - floor_y) / feather);
        if pos[1] < floor_y {
            pos[1] = floor_y;
        }
    }
}
#[cfg(test)]
fn smoke(input: Input<'_>) -> MeshBuf {
    smoke_with_pool(input, None)
}
fn smoke_with_pool(input: Input<'_>, pool: Option<&bevy::tasks::TaskPool>) -> MeshBuf {
    let mut smoke = MeshBuf::default();
    nuclear::append_smoke(&mut smoke, input.effects, input.now, pool);
    // Emit soot in the same back-to-front stream as all other alpha layers.
    for &(p, at, t) in input.particles {
        if input.gpu_vfx_active && is_gpu_vfx_particle(p) {
            continue;
        }
        if !p.smoke {
            if t <= 0.36
                || !(p.burst_flame
                    || matches!(p.contact, Some(ContactKind::Spark | ContactKind::Chip)))
            {
                continue;
            }
            let cool = ((t - 0.36) / 0.64).clamp(0.0, 1.0);
            let env = (std::f32::consts::PI * cool).sin();
            if env <= 0.02 {
                continue;
            }
            let is_flame_ember = p.burst_flame;
            let shade = if is_flame_ember {
                0.13 + cool * 0.07 + noise(p.seed) * 0.04
            } else {
                0.22 + cool * 0.10 + noise(p.seed) * 0.06
            };
            let scale = if is_flame_ember {
                p.edge * (0.52 + cool * 0.55)
            } else {
                (p.edge * (1.15 + cool * 1.45)).clamp(0.55, 2.8)
            };
            let alpha = env * if is_flame_ember { 0.18 } else { 0.20 };
            puff(
                input.eye,
                input.cam_up,
                &mut smoke,
                at,
                scale,
                [shade, shade * 0.94, shade * 0.86, alpha],
                p,
                cool,
            );
            continue;
        }
        if matches!(p.motion, Motion::Spray) {
            let fade = (1.0 - smooth01((t - 0.4) / 0.6)) * 0.74;
            soft_billows(
                &mut smoke,
                at,
                input.eye,
                input.cam_up,
                Vec2::new(0.67, 1.45 - t * 0.7) * p.edge,
                p.velocity.with_y(0.0).normalize_or_zero() * 0.21,
                [0.82, 0.92, 0.98, fade],
                noise(p.seed) * 6.28 + t,
            );
        } else if p.cold_vapor {
            let soot = Vec3::new(0.145, 0.122, 0.185).lerp(Vec3::splat(0.055), smooth01(t * 1.6));
            let fade = smooth01(t * 9.0) * (1.0 - t).powi(2);
            puff(
                input.eye,
                input.cam_up,
                &mut smoke,
                at,
                p.edge * (0.75 + 1.4 * t),
                soot.extend(0.31 * fade).to_array(),
                p,
                t,
            );
        } else if p.trail_smoke {
            let fade = (t * 12.0).min(1.0) * (1.0 - t).powi(2);
            puff(
                input.eye,
                input.cam_up,
                &mut smoke,
                at,
                p.edge * (0.7 + t * 0.8),
                [0.38, 0.39, 0.40, fade * 0.23],
                p,
                t,
            );
        } else if p.steam {
            let fade = (t * 10.0).min(1.0) * (1.0 - t).powi(2);
            puff(
                input.eye,
                input.cam_up,
                &mut smoke,
                at,
                p.edge * (0.75 + t * 0.9),
                [0.74, 0.79, 0.82, fade * 0.26],
                p,
                t,
            );
        } else if p.contact == Some(ContactKind::Foliage) {
            let mat = u16::from(p.dust_material.max(4));
            let mut base = if mat == 4 {
                let tone = fragments::woodland_foliage_tone(
                    input.sim.layout.as_ref(),
                    p.at.x.floor() as i32,
                    p.at.z.floor() as i32,
                );
                fragments::tinted_foliage_colour(tone)
            } else {
                fragments::material_colour(mat)
            };
            let grain = 0.88 + noise(p.seed) * 0.24;
            base[0] = (base[0] * grain).clamp(0.0, 1.0);
            base[1] = (base[1] * (0.90 + noise(p.seed.wrapping_add(7)) * 0.22)).clamp(0.0, 1.0);
            base[2] = (base[2] * grain).clamp(0.0, 1.0);
            base[3] = 0.94 * (1.0 - smooth01((t - 0.70) / 0.30));
            let start = smoke.pos.len();
            if mat == 5 {
                wood_splinter_chip(&mut smoke, at, p.edge, base, p.seed);
            } else {
                conifer_needle_cluster(&mut smoke, at, p.edge, base, p.seed);
            }
            let age = (input.now - p.born).max(0.0);
            let rot_age = if p.floor_y > 0.0 && at.y <= p.floor_y + 0.02 {
                let g = contact_gravity(input.sim).max(1.0);
                let disc =
                    (p.velocity.y * p.velocity.y + 2.0 * g * (p.at.y - p.floor_y).max(0.0)).max(0.0);
                ((p.velocity.y + disc.sqrt()) / g).clamp(0.0, age)
            } else {
                age
            };
            let rotation = Quat::from_rotation_y(rot_age * (3.5 + noise(p.seed) * 7.5))
                * Quat::from_rotation_x(rot_age * (3.0 + noise(p.seed.wrapping_add(9)) * 6.5));
            for v in &mut smoke.pos[start..] {
                *v = (at + rotation * (Vec3::from(*v) - at)).to_array();
            }
            for n in &mut smoke.nrm[start..] {
                *n = (rotation * Vec3::from(*n)).to_array();
            }
        } else if p.contact == Some(ContactKind::Dust) {
            let fade = (t * 12.0).min(1.0) * (1.0 - t).powi(2);
            let shade = 0.43 + noise(p.seed) * 0.08;
            puff(
                input.eye,
                input.cam_up,
                &mut smoke,
                at,
                p.edge * (0.75 + t * 0.65),
                [shade, shade * 0.96, shade * 0.90, fade * 0.32],
                p,
                t,
            );
        } else if p.dust_material != 0 {
            let rgb = match p.dust_material {
                1 => [0.38, 0.31, 0.23],
                4 => [0.24, 0.33, 0.19],
                5 => [0.36, 0.28, 0.19],
                7 => [0.36, 0.34, 0.25],
                8 => [0.39, 0.36, 0.31],
                6 => [0.34, 0.34, 0.32],
                _ => [0.38, 0.36, 0.33],
            };
            let fade = (t * 9.0).min(1.0) * (1.0 - t).powi(2);
            puff(
                input.eye,
                input.cam_up,
                &mut smoke,
                at,
                p.edge * (1.05 + t * 1.55),
                [rgb[0] * 1.06, rgb[1] * 1.02, rgb[2] * 0.96, fade * 0.54],
                p,
                t,
            );
        } else if p.burst_dust {
            let fade = (t * 10.0).min(1.0) * (1.0 - t).powi(2);
            let shade = 0.25 + noise(p.seed) * 0.09;
            let warm = (1.0 - smooth01(t / 0.30)).powi(2);
            puff(
                input.eye,
                input.cam_up,
                &mut smoke,
                at,
                p.edge * (0.72 + t * 0.88),
                [
                    shade + warm * 0.16,
                    shade * 0.89 + warm * 0.06,
                    shade * 0.74,
                    fade * 0.22,
                ],
                p,
                t,
            );
        } else {
            let fade = (t * 8.0).min(1.0) * (1.0 - t).powi(2);
            let shade = 0.12 + t * 0.12 + noise(p.seed) * 0.05;
            let warm = (1.0 - smooth01(t * 2.2)).powi(2);
            puff(
                input.eye,
                input.cam_up,
                &mut smoke,
                at,
                p.edge * (0.68 + t * 1.40),
                [
                    shade * (0.98 + warm * 0.14) + warm * 0.14,
                    shade * 0.95 + warm * 0.045,
                    shade * (1.0 - warm * 0.25),
                    fade * (0.16 + 0.08 * (1.0 - t)),
                ],
                p,
                t,
            );
        }
    }
    smoke
}

#[allow(clippy::too_many_arguments)]
fn puff(
    eye: Vec3,
    cam_up: Vec3,
    buf: &mut MeshBuf,
    at: Vec3,
    edge: f32,
    col: [f32; 4],
    p: &Particle,
    t: f32,
) {
    let dust = p.burst_dust || p.dust_material != 0 || p.contact == Some(ContactKind::Dust);
    let spread = smooth01(t);
    let radii = Vec2::new(
        0.80 + noise(p.seed.wrapping_add(119)) * 0.24 + spread * 0.15,
        if dust { 0.48 + spread * 0.28 } else { 1.12 - spread * 0.22 },
    ) * edge;
    let phase = noise(p.seed) * std::f32::consts::TAU + t * 0.8;
    soft_billows(buf, at, eye, cam_up, radii, Vec3::ZERO, col, phase);
}

// The smoke layer needs alpha blending (additive sparks cannot darken a wreck).
// Two irregular rings fade to transparent with fewer vertices than a box.
#[allow(clippy::too_many_arguments)]
fn soft_billows(
    buf: &mut MeshBuf,
    at: Vec3,
    eye: Vec3,
    cam_up: Vec3,
    radii: Vec2,
    lean: Vec3,
    col: [f32; 4],
    phase: f32,
) {
    let n = (eye - at).normalize_or(Vec3::Z);
    let ref_up = if n.y.abs() > 0.94 {
        cam_up.normalize_or(Vec3::Z)
    } else {
        Vec3::Y
    };
    let right = ref_up
        .cross(n)
        .normalize_or(Vec3::Z.cross(n).normalize_or(Vec3::X));
    let up = n.cross(right).normalize_or(Vec3::Y);
    let base = buf.pos.len() as u32;
    buf.pos.push(at.to_array());
    buf.nrm.push(n.to_array());
    buf.col.push(col);
    for i in 0..10u32 {
        let angle = phase + i as f32 * (std::f32::consts::TAU / 10.0);
        let (y, x) = angle.sin_cos();
        let rim = 1.0 + 0.12 * (angle * 3.0 + phase).sin();
        let taper = 1.0 - lean.length() * y;
        let delta = right * (x * radii.x * taper) + (up * y + lean * y.max(0.0)) * radii.y;
        for (r, alpha) in [(0.47, 0.62), (1.0, 0.0)] {
            buf.pos.push((at + delta * (rim * r)).to_array());
            buf.nrm.push(n.to_array());
            buf.col.push([col[0], col[1], col[2], col[3] * alpha]);
        }
        let a = base + 1 + 2 * i;
        let b = if i == 9 { base + 1 } else { a + 2 };
        buf.idx.extend_from_slice(&[base, a, b, a, a + 1, b, b, a + 1, b + 1]);
    }
}

#[allow(clippy::too_many_arguments)]
fn laser_glints(
    buf: &mut MeshBuf,
    from: Vec3,
    to: Vec3,
    hit: bool,
    scale: f32,
    now: f32,
    eye: Vec3,
    rgb: [f32; 3],
    serial: u32,
) {
    let axis = (to - from).normalize_or(Vec3::X);
    let pulse = 0.88 + 0.12 * (now * 19.0 + serial as f32).sin();
    render::splat::emit_anisotropic_splat(
        buf,
        from + axis * (0.8 * scale),
        axis * (16.0 * scale),
        eye,
        1.5 * scale * pulse,
        0.035,
        2.6,
        [rgb[0], rgb[1], rgb[2], 0.50],
    );
    if !hit {
        return;
    }
    let at = to - axis * (0.25 * scale);
    render::splat::emit_anisotropic_splat(
        buf,
        at,
        -axis * (8.0 * scale),
        eye,
        2.1 * scale * pulse,
        0.03,
        2.0,
        [rgb[0] * 1.15, rgb[1] * 1.15, rgb[2] * 1.15, 0.62],
    );
    let side = axis.any_orthonormal_vector();
    let up = axis.cross(side).normalize_or_zero();
    for (k, radial) in [side, -side, up, -up].into_iter().enumerate() {
        let phase = (now * 2.2 + noise(serial.wrapping_add(k as u32 * 29 + 5))).fract();
        let vel = (radial * 15.0 - axis * 9.0) * scale;
        render::splat::emit_anisotropic_splat(
            buf,
            at + vel * (phase * 0.18),
            vel,
            eye,
            0.55 * scale * (1.0 - phase * 0.4),
            0.09,
            5.0,
            [rgb[0], rgb[1], rgb[2], (1.0 - phase) * 0.65],
        );
    }
}

fn splat(input: Input<'_>) -> MeshBuf {
    let Input {
        sim,
        effects: fx,
        particles,
        eye,
        now,
        fraction,
        first_person_origin,
        ..
    } = input;
    let mut out = MeshBuf::default();
    projectiles::ribbons(&mut out, sim, &fx.timeline, eye, fraction, fx.nuclear_pixel);

    for trace in sim.construction_print_traces() {
        if let Some(from) = sim.commander_tool_tip(trace.actor) {
            let a = point(from);
            let b = point(trace.impact);
            let delta = b - a;
            if delta.length_squared() >= 0.01 {
                let axis = delta.normalize();
                let side = axis.any_orthonormal_vector();
                let up = axis.cross(side).normalize_or_zero();
                let seed = trace.actor as u32;
                render::splat::emit_anisotropic_splat(
                    &mut out,
                    a,
                    axis * 12.0,
                    eye,
                    2.1,
                    0.03,
                    2.0,
                    [7.5, 3.2, 0.55, 0.52],
                );
                render::splat::emit_anisotropic_splat(
                    &mut out,
                    b,
                    -axis * 10.0,
                    eye,
                    2.3,
                    0.03,
                    2.0,
                    [9.5, 5.2, 1.4, 0.62],
                );
                for i in 0..4u32 {
                    let phase = (now * 1.6 + noise(seed.wrapping_add(i * 23 + 3))).fract();
                    let angle = i as f32 * std::f32::consts::FRAC_PI_2 + now * 2.0;
                    let radial = side * angle.cos() + up * angle.sin();
                    let vel = radial * 14.0 - axis * 8.0;
                    render::splat::emit_anisotropic_splat(
                        &mut out,
                        b + vel * (phase * 0.30),
                        vel,
                        eye,
                        0.65 * (1.0 - phase * 0.45),
                        0.09,
                        5.0,
                        [8.5, 3.8, 0.6, (1.0 - phase) * 0.70],
                    );
                }
            }
        }
    }

    for trace in &sim.battle.lasers {
        laser_glints(
            &mut out,
            point(trace.from),
            point(trace.to),
            trace.hit,
            2.0,
            now,
            eye,
            [10.0, 2.4, 0.55],
            trace.serial,
        );
    }
    for trace in &sim.battle.walker_lasers {
        laser_glints(
            &mut out,
            point(trace.from),
            point(trace.to),
            trace.hit,
            2.0,
            now,
            eye,
            [0.55, 3.6, 10.5],
            trace.serial,
        );
    }
    if sim.config.delivery == Delivery::Laser && !sim.battle_mode() {
        for trace in &sim.streams.traces {
            let from = first_person_origin.unwrap_or_else(|| point(trace.from));
            let to = point(trace.to);
            let size = if first_person_origin.is_some() {
                0.35
            } else if sim.gun.kind == RangeUnitKind::Spider {
                3.0
            } else {
                1.0
            };
            laser_glints(
                &mut out,
                from,
                to,
                trace.hit,
                size,
                now,
                eye,
                [8.5, 1.4, 0.45],
                trace.serial,
            );
        }
    }

    if sim.config.delivery == Delivery::MachineGun || sim.battle_mode() {
        for tracer in &fx.tracers {
            let fade = (1.0 - (now - tracer.born) / TRACER_LIFE).clamp(0.0, 1.0);
            let vel = (tracer.head - tracer.tail) / TRACER_LIFE.max(0.01);
            render::splat::emit_anisotropic_splat(
                &mut out,
                tracer.head,
                vel,
                eye,
                0.78,
                0.035,
                6.0,
                [8.5, 5.4, 1.25, 0.85 * fade],
            );
        }
    }

    if sim.battle_mode() {
        for r in sim.battle.rounds.iter().filter(|r| {
            matches!(
                r.weapon,
                BattleWeapon::Blast
                    | BattleWeapon::Kinetic
                    | BattleWeapon::Canister
                    | BattleWeapon::Siege
            )
        }) {
            let prev = point(r.previous);
            let curr = point(r.pos);
            let at = prev.lerp(curr, fraction);
            let vel = (curr - prev) * (sim_core::TICKS_PER_SECOND as f32);
            let radius = if r.weapon == BattleWeapon::Siege {
                2.1
            } else {
                1.25
            };
            render::splat::emit_anisotropic_splat(
                &mut out,
                at,
                vel,
                eye,
                radius,
                0.022,
                4.5,
                [7.2, 4.0, 0.85, 0.78],
            );
        }
    }

    for &(p, at, t) in particles {
        if let Motion::Muzzle { axis, .. } = p.motion {
            let u = axis.any_orthonormal_vector();
            let v = axis.cross(u);
            let len = p.edge * (4.25 + 1.1 * t);
            let fade = 1.0 - smooth01(t);
            for i in 0..5 {
                let a = i as f32 * 1.256637 + noise(p.seed) * 2.1;
                let tip = at
                    + (axis + (u * a.cos() + v * a.sin()) * (0.21 + t * 0.12))
                        * len
                        * (0.72 + noise(p.seed.wrapping_add(i)) * 0.43);
                render::splat::streak(
                    &mut out,
                    at - axis * 1.5,
                    tip,
                    eye,
                    p.edge * 0.46,
                    [5.8, 1.35, 0.09, fade * 0.64],
                );
            }
            render::splat::streak(
                &mut out,
                at - axis * 2.0,
                at + axis * len,
                eye,
                p.edge * 0.63,
                [9.0, 5.2, 1.2, fade],
            );
        }
        if !p.smoke {
            if input.gpu_vfx_active && is_gpu_vfx_particle(p) {
                continue;
            }
            if let Some(kind) = p.contact {
                let col = contact_colour(kind, t);
                match kind {
                    ContactKind::Spark => {
                        if col[3] <= 0.005 {
                            continue;
                        }
                        let age = (now - p.born).max(0.0);
                        let g = contact_gravity(sim);
                        let velocity = match p.motion {
                            Motion::Bounce { time, .. } if age >= time => {
                                p.velocity.with_y(0.0) * 0.62
                                    + Vec3::Y
                                        * ((g * time - p.velocity.y) * 0.32 - g * (age - time))
                            }
                            _ => p.velocity - Vec3::Y * g * age,
                        };
                        let radius = (p.edge * (1.0 - t * 0.45) * 0.85).max(0.18);
                        render::splat::emit_anisotropic_splat(
                            &mut out,
                            at,
                            velocity,
                            eye,
                            radius,
                            0.085,
                            7.5,
                            col,
                        );
                    }
                    ContactKind::Flash => {
                        let radius = (p.edge * (1.0 - t * 0.55) * 0.92).max(0.25);
                        render::splat::emit_anisotropic_splat(
                            &mut out,
                            at,
                            p.velocity,
                            eye,
                            radius,
                            0.04,
                            2.4,
                            col,
                        );
                    }
                    ContactKind::Chip | ContactKind::Dust | ContactKind::Foliage => {}
                }
            }
        }
    }
    out
}

/// Non-emissive alpha-blended Gaussian splats (`AlphaMode::Blend`): water spray
/// droplets/mist streaks and single-drawn ground-shear dust wisps. Never blows
/// out to neon HDR white when overlapping over sunlit water or sand, and never
/// glows self-luminously inside terrain or Dusk shadows.
fn splat_blend(input: Input<'_>) -> MeshBuf {
    let Input {
        particles,
        eye,
        now,
        ..
    } = input;
    let mut out = MeshBuf::default();
    for &(p, at, t) in particles {
        if matches!(p.motion, Motion::Spray) {
            render::splat::streak(
                &mut out,
                at,
                at + (p.velocity - Vec3::Y * (144.0 * t * p.life)) * 0.056,
                eye,
                p.edge * 0.65,
                [0.86, 0.94, 0.99, 0.72 * (1.0 - t)],
            );
            if p.edge < 3.0 {
                render::splat::streak(
                    &mut out,
                    at,
                    at - p.velocity * 0.047,
                    eye,
                    0.45,
                    [0.95, 0.98, 1.0, 0.78 * (1.0 - t)],
                );
            }
            if p.velocity.y > 75.0 && p.edge > 3.0 {
                let base = p.at.lerp(at, 0.10);
                render::splat::streak(
                    &mut out,
                    base,
                    at,
                    eye,
                    p.edge * 0.68,
                    [0.82, 0.92, 0.97, 0.60 * (1.0 - smooth01(t * 1.65))],
                );
            }
            render::splat::streak(
                &mut out,
                p.at,
                p.at + (at - p.at).with_y(0.0) * 0.84,
                eye,
                p.edge * 0.64,
                [0.54, 0.72, 0.82, 0.18 * (1.0 - t)],
            );
        } else if matches!(p.motion, Motion::Track | Motion::Vortex(_)) && p.dust_material != 0 {
            let fade = (t * 10.0).min(1.0) * (1.0 - t).powi(2);
            let rgb = match p.dust_material {
                1 => [0.42, 0.34, 0.25],
                7 => [0.40, 0.37, 0.28],
                8 => [0.43, 0.40, 0.34],
                6 => [0.36, 0.36, 0.34],
                _ => [0.40, 0.38, 0.35],
            };
            let vel = match p.motion {
                Motion::Vortex(_) => {
                    let age = (now - p.born).max(0.0);
                    Quat::from_rotation_y(age * 3.1) * p.velocity
                }
                _ => p.velocity,
            };
            let radius = (p.edge * (1.08 + t * 1.25)).max(0.35);
            render::splat::emit_anisotropic_splat(
                &mut out,
                at,
                vel,
                eye,
                radius,
                0.055,
                2.2,
                [rgb[0], rgb[1], rgb[2], fade * 0.28],
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn construction_light_is_animated_bounded_and_handles_empty_ray() {
        let from = Vec3::new(10.0, 20.0, 30.0);
        let to = Vec3::new(100.0, 40.0, 50.0);
        let mut first = MeshBuf::default();
        let mut next = MeshBuf::default();
        construction_emission(&mut first, from, to, 0.1, 7);
        construction_emission(&mut next, from, to, 0.5, 7);
        assert!(!first.is_empty());
        assert!(first.pos.len() <= 512, "one builder must remain a bounded effect");
        assert_eq!(first.pos.len(), next.pos.len());
        assert_ne!(first.pos, next.pos, "the printer's cubic pulses must move");
        assert!(first.pos.iter().flatten().all(|v| v.is_finite()));
        let mut empty = MeshBuf::default();
        construction_emission(&mut empty, from, from, 0.1, 7);
        assert!(empty.is_empty());
    }
    #[test]
    fn razlom_fronts_fade_without_joining_separate_shots() {
        let (mut sim, _, _) = fixture(0);
        sim.battle.lasers.clear();
        let effects = Effects::default();
        let poses = Poses::new();
        let picture = |sim: &BlastRange| {
            hot(Input {
                sim,
                effects: &effects,
                particles: &[],
                eye: Vec3::new(0.0, 60.0, 120.0),
                cam_up: Vec3::Y,
                now: 0.0,
                fraction: 1.0,
                poses: &poses,
                markers: None,
                single: (None, 2.0),
                first_person_origin: None,
                gpu_vfx_active: false,
            })
        };
        assert!(picture(&sim).pos.is_empty());
        for z in [200, 1200] {
            for channel in -3..=3 {
                sim.battle.razlom_lasers.push(sim_core::blast::weapons::WaveTrace {
                    strength: fx::Fx::ONE,
                    trace: sim_core::blast::weapons::Trace {
                        from: [100, 30, z + channel * 14].map(fx::Fx::from_int),
                        to: [106, 30, z + channel * 14].map(fx::Fx::from_int),
                        hit: false,
                        serial: channel as u32,
                    },
                });
            }
        }
        let bright = picture(&sim);
        assert!(!bright.pos.is_empty());
        for tri in bright.idx.chunks_exact(3) {
            let p = [tri[0], tri[1], tri[2]].map(|i| Vec3::from(bright.pos[i as usize]));
            assert!(
                p[0].distance(p[1]).max(p[1].distance(p[2])).max(p[2].distance(p[0])) < 200.0,
                "geometry joined two distant shots"
            );
        }
        for trace in &mut sim.battle.razlom_lasers {
            trace.strength = fx::Fx::from_ratio(1, 4);
        }
        let dim = picture(&sim);
        let alpha = |b: &MeshBuf| {
            b.col.iter().filter(|c| c[1] == 10.0 && c[2] == 12.0)
                .map(|c| c[3]).reduce(f32::max).unwrap()
        };
        assert!(alpha(&dim) < alpha(&bright) * 0.1);
    }

    #[test]
    fn laser_emission_is_bounded_and_impact_only_on_hit() {
        let from = Vec3::new(10.0, 20.0, 30.0);
        let to = Vec3::new(40.0, 20.0, 30.0);
        let mut miss = MeshBuf::default();
        let mut hit = MeshBuf::default();
        laser_emission(&mut miss, from, to, false, 1.0, 0.2);
        laser_emission(&mut hit, from, to, true, 1.0, 0.2);
        assert!(!miss.is_empty());
        assert!(hit.pos.len() > miss.pos.len());
        assert!(
            hit.pos.len() < 500,
            "laser endpoint geometry is not bounded"
        );
        assert!(miss
            .pos
            .iter()
            .all(|p| Vec3::from(*p).distance(from) < 10.0));
        assert!(hit.pos.iter().any(|p| Vec3::from(*p).distance(to) < 5.0));
    }

    #[test]
    fn siege_ports_follow_turret_and_disappear_with_their_backing() {
        let mut u =
            sim_core::blast::RangeUnit::original_kind(RangeUnitKind::ArtilleryTurretT3, [128, 16, 128]);
        let mut off = MeshBuf::default();
        siege_ports(&mut off, &u, 0.0);
        assert!(off.pos.is_empty());
        let mut charged = MeshBuf::default();
        siege_ports(&mut charged, &u, 1.0);
        assert_eq!(charged.pos.len(), 112);
        assert!(charged.col.iter().all(|c| c[1] > c[0]));
        u.turret_delta = fx::angle::FULL / 4;
        u.turret_pitch = fx::angle::FULL / 16;
        let mut turned = MeshBuf::default();
        siege_ports(&mut turned, &u, 1.0);
        assert_ne!(charged.pos, turned.pos);
        u.removed.push([41, 14, 27]);
        let mut damaged = MeshBuf::default();
        siege_ports(&mut damaged, &u, 1.0);
        assert_eq!(damaged.pos.len(), 76);
    }
    #[test]
    fn siege_ports_light_during_an_actual_battle_charge() {
        use sim_core::blast::battle::Order;
        let mut layout = RangeLayout::from_ron(include_str!(
            "../../../../../../data/range-crawler-field.ron"
        ))
        .unwrap();
        layout.units.truncate(2);
        layout.units[0].kind = RangeUnitKind::ArtilleryTurretT3;
        layout.units[1].kind = RangeUnitKind::Tank;
        layout.units[1].allied = false;
        layout.units[1].at = [540, 16, 320];
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        // Socket coordinates belong to the original turret. Authored turrets
        // supply their own emissives, covered by the default-kind test below.
        sim.units[0] = sim_core::blast::RangeUnit::original_kind(
            RangeUnitKind::ArtilleryTurretT3, sim.units[0].at,
        );
        sim.set_physics_workers(1);
        sim.set_navigation_workers(1);
        sim.start_battle().unwrap();
        assert!(sim.battle_order(0, Order::Ground([400, 16, 320]), None));
        let effects = Effects::default();
        let poses = Poses::new();
        let mut lit = false;
        let mut fired = false;
        for _ in 0..240 {
            sim.step();
            if sim.battle_charge(0).is_some() {
                let b = hot(Input {
                    sim: &sim,
                    effects: &effects,
                    particles: &[],
                    eye: Vec3::new(0.0, 60.0, 120.0),
                    cam_up: Vec3::Y,
                    now: sim.tick as f32 / sim_core::TICKS_PER_SECOND as f32,
                    fraction: 1.0,
                    poses: &poses,
                    markers: None,
                    single: (None, 2.0),
                    first_person_origin: None,
                    gpu_vfx_active: false,
                });
                lit |= b.pos.len() >= 12 && b.col.iter().any(|c| c[1] > 2.0 && c[3] > 0.8);
            }
            if sim.battle.actors[0].fired > 0 {
                fired = true;
                break;
            }
        }
        assert!(lit, "the actual charge never emitted visible port faces");
        assert!(fired, "fixture never completed the shot");
    }

    fn fixture(count: usize) -> (BlastRange, Effects, Poses) {
        let layout = effects_battle_layout();
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        sim.units = [
            RangeUnitKind::Tank,
            RangeUnitKind::Strider,
            RangeUnitKind::Spider,
            RangeUnitKind::Artillery,
            RangeUnitKind::TurretT1,
            RangeUnitKind::TurretT2,
            RangeUnitKind::Base,
            RangeUnitKind::ArtilleryT2,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, kind)| sim_core::blast::RangeUnit::of_kind(kind, [160 + i as i32 * 35, 16, 290]))
        .collect();
        sim.battle.lasers.push(sim_core::blast::weapons::Trace {
            from: [fx::Fx::from_int(20); 3],
            to: [fx::Fx::from_int(160); 3],
            hit: true,
            serial: 0,
        });
        let mut effects = Effects::default();
        for i in 0..count {
            effects.add(
                Vec3::new(i as f32 * 0.3, 10.0, 7.0),
                Vec3::new(8.0, 5.0, 3.0),
                0.0,
                2.0,
                2.0 + (i % 7) as f32,
                i % 3 != 0,
            );
            let p = effects.particles.last_mut().unwrap();
            p.burst_dust = i % 5 == 0;
            p.burst_flame = i % 7 == 0;
            p.stream = i % 11 == 0;
            p.dust_material = if i % 13 == 0 { 1 } else { 0 };
            if i % 23 == 0 {
                p.motion = Motion::Spray;
                p.smoke = true;
            } else if p.dust_material != 0 {
                p.motion = Motion::Track;
                p.smoke = true;
            }
            p.contact = match i % 17 {
                0 => Some(ContactKind::Flash),
                1 => Some(ContactKind::Spark),
                2 => Some(ContactKind::Chip),
                3 => Some(ContactKind::Dust),
                _ => None,
            };
            if let Some(kind) = p.contact {
                p.smoke = kind == ContactKind::Dust;
            }
            p.burst_flash = i % 19 == 0 && !p.smoke && p.contact.is_none();
        }
        for i in 0..32 {
            effects.tracers.push(Tracer {
                tail: Vec3::new(i as f32, 20.0, 30.0),
                head: Vec3::new(i as f32 + 8.0, 22.0, 33.0),
                born: 0.35,
            });
        }
        let mut poses = Poses::new();
        for (id, unit) in sim.units.iter().enumerate() {
            for (part, body) in std::iter::once((None, &unit.body)).chain(
                unit.body
                    .segments
                    .iter()
                    .enumerate()
                    .map(|(i, s)| (Some(i), &s.body)),
            ) {
                for turret in [false, true] {
                    poses.insert(
                        (id, part, turret),
                        Transform::from_translation(Vec3::new(id as f32 * 35.0, 20.0, 60.0))
                            .with_rotation(Quat::from_rotation_y(0.7)),
                    );
                }
                effects.heat_spots.push((
                    HeatCell {
                        unit: id as u16,
                        part: part.map_or(0, |i| i as u8 + 1),
                        at: [body.vol.nx / 2, body.vol.ny / 2, body.vol.nz / 2],
                    },
                    sim.thermal_tuning.glow * 2,
                ));
            }
        }
        (sim, effects, poses)
    }
    fn particles(effects: &Effects) -> Vec<(&Particle, Vec3, f32)> {
        // A fixed camera order, including ties; both layers must preserve it.
        effects
            .particles
            .iter()
            .rev()
            .map(|p| (p, p.at, 0.2))
            .collect()
    }
    fn legacy(buffer: MeshBuf) -> Option<Mesh> {
        if buffer.is_empty() {
            return None;
        }
        let mut result = mesh(&buffer);
        result.asset_usage = RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
        Some(result)
    }
    fn same(a: &Option<Mesh>, b: &Option<Mesh>) {
        assert_eq!(a.is_some(), b.is_some());
        if let (Some(a), Some(b)) = (a, b) {
            for attr in [
                Mesh::ATTRIBUTE_POSITION,
                Mesh::ATTRIBUTE_NORMAL,
                Mesh::ATTRIBUTE_COLOR,
                Mesh::ATTRIBUTE_UV_0,
                Mesh::ATTRIBUTE_TANGENT,
            ] {
                assert_eq!(a.attribute(attr), b.attribute(attr));
            }
            assert_eq!(
                a.indices().map(|i| i.iter().collect::<Vec<_>>()),
                b.indices().map(|i| i.iter().collect::<Vec<_>>())
            );
            assert_eq!(a.asset_usage, b.asset_usage);
        }
    }
    #[test]
    fn layers_preserve_cloned_mesh_attributes_across_workers_and_render_modes() {
        let pools: Vec<_> = [1, 2, 4, 8]
            .into_iter()
            .map(|workers| {
                bevy::tasks::TaskPoolBuilder::new()
                    .num_threads(workers)
                    .build()
            })
            .collect();
        let (mut sim, effects, poses) = fixture(CAP);
        let all = particles(&effects);
        for battle in [false, true] {
            sim.layout.as_mut().unwrap().battle = battle;
            for delivery in [Delivery::Laser, Delivery::MachineGun, Delivery::Kinetic] {
                sim.config.delivery = delivery;
                for count in [0, 1, 31, 32, 255, 256, CAP] {
                    let input = Input {
                        sim: &sim,
                        effects: &effects,
                        particles: &all[..count],
                        eye: Vec3::new(0.0, 60.0, 120.0),
                        cam_up: Vec3::Y,
                        now: 0.4,
                        fraction: 0.3,
                        poses: &poses,
                        markers: None,
                        first_person_origin: None,
                        gpu_vfx_active: false,
                        single: (None, 2.0),
                    };
                    let reference = Prepared {
                        hot: legacy(hot(input)),
                        smoke: legacy(smoke(input)),
                        splat: legacy(splat(input)),
                        splat_blend: legacy(splat_blend(input)),
                    };
                    for pool in std::iter::once(None).chain(pools.iter().map(Some)) {
                        let result = prepare(input, pool);
                        same(&reference.hot, &result.hot);
                        same(&reference.smoke, &result.smoke);
                        same(&reference.splat, &result.splat);
                        same(&reference.splat_blend, &result.splat_blend);
                    }
                }
            }
        }
    }
    #[test]
    fn empty_layers_stay_absent_and_nested_jobs_finish_on_small_pools() {
        let (mut sim, effects, poses) = fixture(CAP);
        let all = particles(&effects);
        for workers in [1, 2, 4] {
            let pool = bevy::tasks::TaskPoolBuilder::new()
                .num_threads(workers)
                .build();
            let input = Input {
                sim: &sim,
                effects: &effects,
                particles: &all,
                eye: Vec3::new(0.0, 60.0, 120.0),
                cam_up: Vec3::Y,
                now: 0.4,
                fraction: 1.0,
                poses: &poses,
                markers: None,
                first_person_origin: None,
                gpu_vfx_active: false,
                single: (None, 2.0),
            };
            let expected = prepare(input, None);
            let mut results = pool.scope(|scope| {
                let pool = &pool;
                scope.spawn(async move { prepare(input, Some(pool)) });
            });
            let result = results.pop().unwrap();
            same(&expected.hot, &result.hot);
            same(&expected.smoke, &result.smoke);
            same(&expected.splat, &result.splat);
            same(&expected.splat_blend, &result.splat_blend);
        }
        sim.config.delivery = Delivery::Kinetic;
        sim.layout.as_mut().unwrap().battle = false;
        sim.battle.lasers.clear();
        let empty = Effects::default();
        let result = prepare(
            Input {
                sim: &sim,
                effects: &empty,
                particles: &[],
                eye: Vec3::new(0.0, 60.0, 120.0),
                cam_up: Vec3::Y,
                now: 0.0,
                fraction: 0.0,
                poses: &poses,
                markers: None,
                first_person_origin: None,
                gpu_vfx_active: false,
                single: (None, 2.0),
            },
            None,
        );
        assert!(
            result.hot.is_none()
                && result.smoke.is_none()
                && result.splat.is_none()
                && result.splat_blend.is_none()
        );
    }
    #[test]
    fn owned_mesh_moves_buffers_and_preserves_optional_surface_attributes() {
        let mut buffer = MeshBuf::default();
        cube(&mut buffer, Vec3::ZERO, 4.0, [1.0; 4]);
        buffer.uv.resize(buffer.pos.len(), [0.2, 0.3]);
        buffer.tan.resize(buffer.pos.len(), [1.0, 0.0, 0.0, 1.0]);
        let expected = mesh(&buffer);
        let position = buffer.pos.as_ptr();
        let owned = fire_mesh(buffer);
        let bevy::mesh::VertexAttributeValues::Float32x3(values) =
            owned.attribute(Mesh::ATTRIBUTE_POSITION).unwrap()
        else {
            panic!("position format");
        };
        assert_eq!(position, values.as_ptr(), "vertices were copied");
        for attr in [
            Mesh::ATTRIBUTE_POSITION,
            Mesh::ATTRIBUTE_NORMAL,
            Mesh::ATTRIBUTE_COLOR,
            Mesh::ATTRIBUTE_UV_0,
            Mesh::ATTRIBUTE_TANGENT,
        ] {
            assert_eq!(expected.attribute(attr), owned.attribute(attr));
        }
    }
    #[inline(never)]
    fn cloned_reference(input: Input<'_>) -> Prepared {
        Prepared {
            hot: legacy(hot(input)),
            smoke: legacy(smoke(input)),
            splat: legacy(splat(input)),
            splat_blend: legacy(splat_blend(input)),
        }
    }
    fn nuclear_fixture(count: usize) -> (BlastRange, Effects, Poses) {
        let (mut sim, mut effects, poses) = fixture(0);
        sim.layout.as_mut().unwrap().battle = false;
        sim.config.delivery = Delivery::Kinetic;
        sim.battle.lasers.clear();
        effects.tracers.clear();
        effects.heat_spots.clear();
        for i in 0..count {
            let at = Vec3::new(i as f32 * 1200.0, 16.0, -30.0);
            effects.nuclear_cloud(at, 0.0, 2048.0);
            for sector in 0..8 {
                let a = sector as f32 * std::f32::consts::TAU / 8.0;
                effects
                    .nuclear_fronts
                    .last_mut()
                    .unwrap()
                    .observe(at + Vec3::new(a.cos(), 0.0, a.sin()) * 800.0, 0.5);
            }
        }
        (sim, effects, poses)
    }
    #[test]
    fn strategic_layers_match_serial_on_small_pools_through_cooling_and_expiry() {
        let pools: Vec<_> = [1, 2, 4]
            .into_iter()
            .map(|n| bevy::tasks::TaskPoolBuilder::new().num_threads(n).build())
            .collect();
        for count in [1, nuclear::CAP] {
            let (sim, effects, poses) = nuclear_fixture(count);
            for now in [0.0, 0.5, 0.75, 3.0, 6.0, 12.0, nuclear::LIFE] {
                let input = Input {
                    sim: &sim,
                    effects: &effects,
                    particles: &[],
                    eye: Vec3::new(0.0, 60.0, 120.0),
                    cam_up: Vec3::Y,
                    now,
                    fraction: 1.0,
                    poses: &poses,
                    markers: None,
                    first_person_origin: None,
                    gpu_vfx_active: false,
                    single: (None, 2.0),
                };
                let expected = prepare(input, None);
                for pool in &pools {
                    let result = prepare(input, Some(pool));
                    same(&expected.hot, &result.hot);
                    same(&expected.smoke, &result.smoke);
                    same(&expected.splat, &result.splat);
                    same(&expected.splat_blend, &result.splat_blend);
                }
                assert!(expected.splat.is_none() && expected.splat_blend.is_none());
                if now >= 12.0 {
                    assert!(expected.hot.is_none());
                }
                if now >= nuclear::LIFE {
                    assert!(expected.smoke.is_none());
                }
            }
        }
    }
    #[test]
    fn splat_layer_emits_anisotropic_uv_quads_for_sparks_flashes_tracers_and_lasers() {
        let (sim, effects, poses) = fixture(64);
        let all = particles(&effects);
        let input = Input {
            sim: &sim,
            effects: &effects,
            particles: &all,
            eye: Vec3::new(0.0, 60.0, 120.0),
            cam_up: Vec3::Y,
            now: 0.4,
            fraction: 0.5,
            poses: &poses,
            markers: None,
            first_person_origin: None,
            gpu_vfx_active: false,
            single: (None, 2.0),
        };
        let prepared = prepare(input, None);
        let mesh = prepared.splat.expect("splat layer should be populated");
        let vcount = mesh.count_vertices();
        assert!(vcount > 0 && vcount.is_multiple_of(4));
        assert_eq!(mesh.indices().map(|i| i.len()), Some(vcount / 4 * 6));
        assert!(mesh.attribute(Mesh::ATTRIBUTE_UV_0).is_some());
        assert!(mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some());

        let blend = prepared
            .splat_blend
            .expect("alpha-blended splat layer should populate spray and track dust");
        let bv = blend.count_vertices();
        assert!(bv > 0 && bv.is_multiple_of(4));
        assert!(blend.attribute(Mesh::ATTRIBUTE_UV_0).is_some());
    }
    #[test]
    #[ignore = "manual strategic-layer timing without competing workloads"]
    fn bench_nuclear_layers() {
        let pools: Vec<_> = [1, 2, 4]
            .into_iter()
            .map(|n| bevy::tasks::TaskPoolBuilder::new().num_threads(n).build())
            .collect();
        println!("NUCLEAR events,age,workers,median_us,p95_us");
        for count in [1, nuclear::CAP] {
            let (sim, effects, poses) = nuclear_fixture(count);
            for now in [1.0, 6.0, 18.0] {
                let input = Input {
                    sim: &sim,
                    effects: &effects,
                    particles: &[],
                    eye: Vec3::new(0.0, 60.0, 120.0),
                    cam_up: Vec3::Y,
                    now,
                    fraction: 1.0,
                    poses: &poses,
                    markers: None,
                    first_person_origin: None,
                    gpu_vfx_active: false,
                    single: (None, 2.0),
                };
                let mut times = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
                for round in 0..64usize {
                    for offset in 0..4 {
                        let case = (round + offset) % 4;
                        let pool = case.checked_sub(1).map(|i| &pools[i]);
                        let begin = std::time::Instant::now();
                        let result = prepare(std::hint::black_box(input), pool);
                        std::hint::black_box(&result);
                        let elapsed = begin.elapsed().as_nanos();
                        if round >= 4 {
                            times[case].push(elapsed);
                        }
                    }
                }
                for (case, values) in times.iter_mut().enumerate() {
                    values.sort_unstable();
                    let workers = [0, 1, 2, 4][case];
                    println!(
                        "NUCLEAR {count},{now},{workers},{:.2},{:.2}",
                        values[30] as f64 / 1000.0,
                        values[57] as f64 / 1000.0
                    );
                }
            }
        }
    }
    #[inline(never)]
    fn owned_reference(input: Input<'_>) -> Prepared {
        Prepared {
            hot: ready(hot(input)),
            smoke: ready(smoke(input)),
            splat: ready(splat(input)),
            splat_blend: ready(splat_blend(input)),
        }
    }
    #[test]
    #[ignore = "manual geometry preparation timing without competing workloads"]
    fn bench_frame_geometry() {
        let (sim, effects, poses) = fixture(CAP);
        let particles = particles(&effects);
        let input = Input {
            sim: &sim,
            effects: &effects,
            particles: &particles,
            eye: Vec3::new(0.0, 60.0, 120.0),
            cam_up: Vec3::Y,
            now: 0.4,
            fraction: 0.3,
            poses: &poses,
            markers: None,
            first_person_origin: None,
            gpu_vfx_active: false,
            single: (None, 2.0),
        };
        let workers = [0, 1, 2, 4, 8];
        let pools: Vec<_> = workers
            .iter()
            .map(|&workers| {
                (workers > 0).then(|| {
                    bevy::tasks::TaskPoolBuilder::new()
                        .num_threads(workers)
                        .build()
                })
            })
            .collect();
        let mut times = vec![Vec::new(); 7];
        // Rotate cases and warm every allocator/pool path first. Dynamic
        // inputs prevent the reference from specializing a constant frame.
        for round in 0..220 {
            for offset in 0..7 {
                let case = (round + offset) % 7;
                let start = std::time::Instant::now();
                let input = std::hint::black_box(input);
                let result = match case {
                    0..=4 => prepare(input, pools[case].as_ref()),
                    5 => cloned_reference(input),
                    _ => owned_reference(input),
                };
                std::hint::black_box(&result);
                let elapsed = start.elapsed().as_nanos();
                if round >= 20 {
                    times[case].push(elapsed);
                }
            }
        }
        for (case, times) in times.iter_mut().enumerate() {
            times.sort_unstable();
            let name = match case {
                0..=4 => format!("workers={}", workers[case]),
                5 => "cloned_reference".into(),
                _ => "owned_reference".into(),
            };
            println!(
                "FIRE {name} mean_ns={} p99_ns={}",
                times.iter().sum::<u128>() / times.len() as u128,
                times[198]
            );
        }
    }

    #[test]
    fn siege_ports_handles_default_artillery_turret_t3_without_oob() {
        let mut buf = MeshBuf::default();
        let unit = sim_core::blast::RangeUnit::of_kind(RangeUnitKind::ArtilleryTurretT3, [200, 16, 200]);
        siege_ports(&mut buf, &unit, 0.85);
        if unit.authored_template().is_some() {
            assert!(buf.is_empty());
        } else {
            assert!(!buf.is_empty());
        }
    }

    #[test]
    fn hot_sparks_cool_along_blackbody_curve_into_dark_smoke_and_dust_puffs_within_cap() {
        assert_eq!(CAP, 2400);
        let early = contact_colour(ContactKind::Spark, 0.05);
        let mid = contact_colour(ContactKind::Spark, 0.45);
        let late = contact_colour(ContactKind::Spark, 0.92);
        assert!(early[0] > 9.0 && early[1] > 6.0 && early[3] > 0.9);
        assert!(mid[0] < early[0] && mid[2] < early[2]);
        assert!(late[3] < 0.05, "cooled spark additive glow must fade out");

        let sim = BlastRange::new(config(false, false));
        let effects = Effects::default();
        let poses = Poses::new();
        let spark = Particle {
            motion: Motion::Free,
            at: Vec3::new(50.0, 20.0, 50.0),
            velocity: Vec3::new(6.0, 10.0, 2.0),
            born: 0.0,
            life: 0.8,
            edge: 0.9,
            seed: 42,
            smoke: false,
            cold_vapor: false,
            trail_smoke: false,
            steam: false,
            stream: false,
            burst_flash: false,
            burst_flame: false,
            burst_dust: false,
            dust_material: 0,
            contact: Some(ContactKind::Spark),
            floor_y: 16.0,
            gpu_emitted: false,
        };
        let early_slice = [(&spark, spark.at, 0.12f32)];
        let cooled_slice = [(&spark, spark.at + Vec3::new(3.0, 2.0, 1.0), 0.68f32)];
        let mk_input = |particles, now| Input {
            sim: &sim,
            effects: &effects,
            particles,
            eye: Vec3::new(0.0, 60.0, 120.0),
            cam_up: Vec3::Y,
            now,
            fraction: 1.0,
            poses: &poses,
            markers: None,
            single: (None, 2.0),
            first_person_origin: None,
            gpu_vfx_active: false,
        };
        assert!(smoke(mk_input(&early_slice, 0.10)).is_empty());
        let cooled_smoke = smoke(mk_input(&cooled_slice, 0.55));
        assert!(
            !cooled_smoke.is_empty(),
            "cooling spark must transition into dark soot/dust smoke puff"
        );
        assert!(cooled_smoke.col.iter().all(|c| c[0] < 0.40));
        assert!(cooled_smoke.col[0][3] > 0.05);
        assert!(cooled_smoke.col[2..].iter().step_by(2).all(|c| c[3] == 0.0));
        assert_eq!(cooled_smoke.pos.len(), 21);
        let flame = Particle { contact: None, ..spark };
        let burning = [(&flame, flame.at, 0.25)];
        let fire = hot(mk_input(&burning, 0.20));
        assert_eq!(fire.pos.len(), 21);
        assert!(fire.col[0][3] > fire.col[1][3] && fire.col[2][3] == 0.0);
        assert!(fire.idx.iter().all(|&i| i < 21));

        // Non-emissive water spray and track/vortex dust must render via LDR
        // alpha-blended `splat_blend`, never via additive `splat`.
        let spray = Particle {
            motion: Motion::Spray,
            smoke: true,
            contact: None,
            velocity: Vec3::new(12.0, 60.0, 4.0),
            edge: 2.2,
            ..spark
        };
        let vortex = Particle {
            motion: Motion::Vortex(Vec3::new(45.0, 16.0, 45.0)),
            smoke: true,
            contact: None,
            dust_material: 1,
            velocity: Vec3::new(8.0, 2.8, -14.0),
            edge: 3.4,
            ..spark
        };
        let non_emissive = [(&spray, spray.at, 0.25), (&vortex, vortex.at, 0.35)];
        let add_out = splat(mk_input(&non_emissive, 0.25));
        let blend_out = splat_blend(mk_input(&non_emissive, 0.25));
        assert!(add_out.is_empty(), "water spray and soil dust must not emit additive splats");
        assert!(!blend_out.is_empty(), "water spray and soil dust must emit alpha-blended splats");
        assert!(
            blend_out.col.iter().all(|c| c[0] <= 1.0 && c[1] <= 1.0 && c[2] <= 1.0),
            "non-emissive spray/dust colours must remain LDR <= 1.0"
        );
    }

    #[test]
    fn gpu_vfx_active_slashes_cpu_billow_fan_vertices_and_routes_bursts_and_debris_trails() {
        let (sim, mut effects, poses) = fixture(0);
        // Measure baseline structured hot geometry (lasers, tracers, heat spots) before the burst.
        let baseline_hot_verts = hot(Input {
            sim: &sim,
            effects: &effects,
            particles: &[],
            eye: Vec3::new(0.0, 60.0, 120.0),
            cam_up: Vec3::Y,
            now: 0.25,
            fraction: 0.5,
            poses: &poses,
            markers: None,
            single: (None, 2.0),
            first_person_origin: None,
            gpu_vfx_active: true,
        })
        .pos
        .len();
        assert!(
            baseline_hot_verts > 0,
            "structured lasers/tracers/heat spots must remain on CPU"
        );

        effects.shell_burst(Vec3::new(120.0, 20.0, 120.0), 0.1, 2300, 32);
        let all = particles(&effects);

        let cpu_input = Input {
            sim: &sim,
            effects: &effects,
            particles: &all,
            eye: Vec3::new(0.0, 60.0, 120.0),
            cam_up: Vec3::Y,
            now: 0.25,
            fraction: 0.5,
            poses: &poses,
            markers: None,
            single: (None, 2.0),
            first_person_origin: None,
            gpu_vfx_active: false,
        };
        let gpu_input = Input {
            gpu_vfx_active: true,
            ..cpu_input
        };

        let cpu_smoke = smoke(cpu_input);
        let gpu_smoke = smoke(gpu_input);
        assert!(
            cpu_smoke.pos.len() > 500,
            "expected legacy CPU fan mesh for shell burst smoke, got {} verts",
            cpu_smoke.pos.len()
        );
        assert!(
            gpu_smoke.pos.is_empty(),
            "GPU VFX offload must retire per-frame CPU 21-vert smoke fan rebuilds, got {} verts",
            gpu_smoke.pos.len()
        );

        let cpu_hot = hot(cpu_input);
        let gpu_hot = hot(gpu_input);
        assert!(
            cpu_hot.pos.len() > baseline_hot_verts + 400,
            "expected legacy CPU blast fireball fan vertices above baseline ({} vs {})",
            cpu_hot.pos.len(),
            baseline_hot_verts
        );
        assert_eq!(
            gpu_hot.pos.len(),
            baseline_hot_verts,
            "GPU VFX offload must eliminate all CPU blast fireball fan verts while preserving structured beams/tracers/heat spots"
        );

        // Forwarding the burst to GpuVfxQueue populates 6-way lit puffs + additive sparks.
        let mut queue = render::vfx_gpu::GpuVfxQueue::default();
        queue.begin_frame(0.25, 38.0, 1);
        for p in &effects.particles {
            if is_gpu_vfx_particle(p) {
                emit_particle_to_gpu(&mut queue, &sim, p, 0.25, 16.0);
            }
        }
        assert!(
            queue.pending_len() >= BURST_PARTICLES,
            "expected burst particles routed to GPU VFX queue, got {}",
            queue.pending_len()
        );

        // Flying debris fragments emit continuous smoke/ember trails into GpuVfxQueue.
        let before_trails = queue.pending_len();
        let mut frag_gpu = render::fragment_gpu::FragmentGpuInput::default();
        let mut molten = render::fragment_gpu::GpuFragmentSlot::FREE;
        molten.pos_scale = [120.0, 40.0, 120.0, 1.0];
        molten.meta = [0, 13u32 << 16, 0, 1.0f32.to_bits()];
        frag_gpu.set_slot(0, molten);
        frag_gpu.set_active_motion(vec![render::fragment_gpu::GpuActiveMotion {
            delta_pos: [1.5, 0.8, -0.5, 0.0],
            rot_prev: [0.0, 0.0, 0.0, 1.0],
        }]);
        emit_fragment_trails_to_gpu(&mut queue, &sim, &frag_gpu, 1, 16.0);
        assert!(
            queue.pending_len() > before_trails,
            "flying GPU debris fragments must emit smoke/ember trails into GpuVfxQueue"
        );
    }
}
