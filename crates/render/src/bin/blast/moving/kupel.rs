//! Visual presentation for Kupel T4's open step-well crucible, four acoustic
//! resonator bells, and multi-target standing-wave voxel sintering arcs.
//! Simulation owns all repair, scrap-melting, and bell-connectivity rules.
use super::*;

fn bell_mouth(index: usize) -> [f32; 3] {
    let (lo, hi) = voxel::unit::KUPEL_BELLS[index];
    [(lo[0] + hi[0]) as f32 * 0.5, lo[1] as f32, (lo[2] + hi[2]) as f32 * 0.5]
}

const OCTAGON: [[f32; 2]; 8] = [
    [1.0, 0.0],
    [0.70710677, 0.70710677],
    [0.0, 1.0],
    [-0.70710677, 0.70710677],
    [-1.0, 0.0],
    [-0.70710677, -0.70710677],
    [0.0, -1.0],
    [0.70710677, -0.70710677],
];

pub(crate) fn animate(scene: Res<Scene>, visual: Res<Visual>, mut giz: Gizmos) {
    let phase = (scene.sim.tick as f32 + scene.visual_fraction()) * 0.16;
    for (id, u) in scene.sim.units.iter().enumerate() {
        if u.kind != RangeUnitKind::KupelT4 || !u.status.alive {
            continue;
        }
        let bells = scene.sim.kupel_bells(id);
        let mut active_bells = [0usize; 4];
        let mut intact = 0usize;
        for (bi, ok) in bells.into_iter().enumerate() {
            if ok {
                active_bells[intact] = bi;
                intact += 1;
            }
        }
        if intact == 0 {
            continue;
        }

        let Some(frame) = visual.frame_poses.get(id) else { continue; };
        // kupel() is 76 x 58 x 68 at 200 mm (2.0 world units/voxel), centered at (38, 0, 34).
        let point = |x: f32, y: f32, z: f32| {
            frame.pos + frame.hull * (Vec3::new(x - 38.0, y, z - 34.0) * 2.0)
        };

        let targets = scene.sim.kupel_targets(id);
        let (scrap, crawlers, has_feed) = scene.sim.kupel_sources(id);
        let working = !targets.is_empty() || scrap > 0 || crawlers > 0;

        // 1. Sunken 5-tier octagonal step-well resonance waves (y = 25..38.5).
        let ring_count = if working { 3 } else { 1 };
        for k in 0..ring_count {
            let progress = if working {
                (phase * 0.38 + k as f32 / ring_count as f32).fract()
            } else {
                0.15 + 0.08 * (phase * 0.7).sin()
            };
            let y = 25.0 + progress * 13.5;
            let rx = 6.2 + progress * 11.2;
            let rz = 5.4 + progress * 9.8;
            let fade = (1.0 - progress).clamp(0.18, 1.0);
            let ring_col = if !targets.is_empty() && has_feed {
                Color::srgba(0.36, 0.96, 0.88, 0.56 * fade)
            } else {
                Color::srgba(1.0, 0.68, 0.24, (if working { 0.62 } else { 0.34 }) * fade)
            };
            for i in 0..8 {
                let a = OCTAGON[i];
                let b = OCTAGON[(i + 1) % 8];
                giz.line(
                    point(38.0 + a[0] * rx, y, 34.0 + a[1] * rz),
                    point(38.0 + b[0] * rx, y, 34.0 + b[1] * rz),
                    ring_col,
                );
            }
        }

        // 2. Chime halos under each intact suspended bronze resonator bell + focal filament.
        let focus = point(38.0, 34.0, 34.0);
        for slot in 0..intact {
            let bi = active_bells[slot];
            let [bx, by, bz] = bell_mouth(bi);
            let pulse = 0.5 + 0.5 * (phase * 1.6 + bi as f32 * 1.57).sin();
            let rad = 2.6 + 0.65 * pulse;
            let halo_col = if working {
                Color::srgba(1.0, 0.78, 0.32, 0.42 + 0.28 * pulse)
            } else {
                Color::srgba(0.95, 0.66, 0.26, 0.24 + 0.12 * pulse)
            };
            for i in 0..8 {
                let a = OCTAGON[i];
                let b = OCTAGON[(i + 1) % 8];
                giz.line(
                    point(bx + a[0] * rad, by, bz + a[1] * rad),
                    point(bx + b[0] * rad, by, bz + b[1] * rad),
                    halo_col,
                );
            }
            if working {
                let mouth = point(bx, by - 0.3, bz);
                giz.line(
                    mouth,
                    focus,
                    Color::srgba(1.0, 0.74, 0.30, 0.22 + 0.16 * pulse),
                );
            }
        }

        // 3. Standing-wave acoustic sintering arcs from intact bells to up to 4 damaged allies.
        for (ti, &target_id) in targets.iter().enumerate() {
            let Some(other) = scene.sim.units.get(target_id).filter(|o| o.status.alive) else {
                continue;
            };
            let bi = active_bells[ti % intact];
            let [bx, by, bz] = bell_mouth(bi);
            let start = point(bx, by, bz);
            let Some(other_frame) = visual.frame_poses.get(target_id) else { continue; };
            let other_scale = other.body.mm as f32 / voxel::unit::WORLD_MM as f32;
            let end = other_frame.pos + Vec3::Y * (f32::from(other.body.vol.ny) * 0.52 * other_scale);

            let chord = end - start;
            let horiz = Vec3::new(-chord.z, 0.0, chord.x).normalize_or_zero();
            let lift = 22.0 + (ti as f32) * 3.5;
            let steps = 20usize;
            let mut prev = start;
            for step in 1..=steps {
                let t = step as f32 / steps as f32;
                let envelope = (std::f32::consts::PI * t).sin();
                let wave = if has_feed {
                    (t * std::f32::consts::TAU * 3.0 - phase * 2.4 + ti as f32).sin() * 2.4
                } else {
                    (t * std::f32::consts::TAU * 1.5 - phase).sin() * 0.8
                };
                let next = start.lerp(end, t)
                    + Vec3::Y * (envelope * lift)
                    + horiz * (envelope * wave);
                let col = if has_feed {
                    let node_glow =
                        0.5 + 0.5 * (t * std::f32::consts::TAU * 3.0 - phase * 2.4).cos();
                    Color::srgba(
                        0.34 + 0.58 * node_glow,
                        0.92 + 0.06 * node_glow,
                        0.86 + 0.12 * node_glow,
                        0.46 + 0.36 * envelope,
                    )
                } else {
                    Color::srgba(1.0, 0.62, 0.22, 0.24 + 0.18 * envelope)
                };
                if has_feed || step % 2 == 0 {
                    giz.line(prev, next, col);
                }
                prev = next;
            }

            if has_feed {
                let target_rad = (f32::from(other.body.vol.nx.max(other.body.vol.nz))
                    * 0.36
                    * other_scale)
                    .clamp(6.0, 28.0);
                let spin = phase * 0.45 + ti as f32 * 0.8;
                let (s, c) = spin.sin_cos();
                for i in 0..8 {
                    let a = OCTAGON[i];
                    let b = OCTAGON[(i + 1) % 8];
                    let ra = Vec3::new(a[0] * c - a[1] * s, 0.0, a[0] * s + a[1] * c) * target_rad;
                    let rb = Vec3::new(b[0] * c - b[1] * s, 0.0, b[0] * s + b[1] * c) * target_rad;
                    giz.line(
                        end + ra,
                        end + rb,
                        Color::srgba(0.42, 0.98, 0.90, 0.48),
                    );
                }
            }
        }
    }
}
