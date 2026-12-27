//! Terrain grains shed a short wake on lift-off. Only incandescent material
//! keeps smoking in free flight. This is a read of the GPU slot mirror.
use super::*;
use render::{
    fragment_gpu::FlyingFragmentTrail,
    vfx_gpu::{GpuParticle, ParticleArchetype, ParticleBlend},
};

#[derive(Clone, Copy)]
struct Wake {
    drift: Vec3,
    life: f32,
    start: f32,
    end: f32,
    colour: [f32; 4],
    hot: bool,
}

fn wake(tr: &FlyingFragmentTrail, ground: Option<f32>, seed: u32) -> Option<Wake> {
    // Same material IDs as RangeTerrain and fragment_shade. Non-burning
    // armour, cold glass, wet matter and leaves must not draw smoke arcs.
    let hot = matches!(tr.material, 13 | 14 | 16);
    let sample = |i: u32| noise(seed.wrapping_add(i));
    let radius = tr.radius.clamp(0.35, 3.8);
    if hot {
        let start = (radius * 0.89).max(0.86);
        return Some(Wake {
            drift: tr.vel * 0.16 + Vec3::Y * 2.6,
            life: 0.39 + sample(12) * 0.32,
            start,
            end: start * (1.9 + sample(9) * 0.9),
            colour: [0.087, 0.076, 0.069, 0.26 + 0.12 * sample(3)],
            hot,
        });
    }
    let powder = match tr.material {
        1 | 7 | 8 => [0.217, 0.165, 0.106],
        10 => [0.38, 0.277, 0.14],
        2 | 6 | 17..=19 => [0.219, 0.206, 0.186],
        _ => return None,
    };
    let floor = ground?;
    let gap = (tr.pos.y - floor - radius).max(0.);
    let lift = smooth01((tr.vel.y - 3.) / 24.);
    let depth = 1. - smooth01(gap / (8. + 1.2 * radius));
    if lift * depth < 0.08 {
        return None;
    }
    // Scatter individual billows at the foot of the fan. Do not put an
    // opaque bead on every passing grain at an exact 30 Hz cadence.
    let bias = Vec3::new(sample(2) - 0.5, sample(4) * 0.63, sample(7) - 0.5);
    let start = (radius * 1.36).clamp(1.0, 3.9);
    Some(Wake {
        drift: tr.vel * 0.07 + bias * 10.,
        life: 0.31 + sample(8) * 0.36,
        start,
        end: start * (2.42 + 1.18 * sample(3)),
        colour: [
            powder[0],
            powder[1],
            powder[2],
            lift * depth * (0.092 + 0.094 * sample(12)),
        ],
        hot,
    })
}
pub(super) fn emit_fragment_trails_to_gpu(
    queue: &mut render::vfx_gpu::GpuVfxQueue,
    sim: &BlastRange,
    fragments_gpu: &render::fragment_gpu::FragmentGpuInput,
    trail_phase: u32,
    floor_y: f32,
) {
    let mut trails = Vec::with_capacity(64);
    fragments_gpu.sample_flying_trails(trail_phase, 64, 0.35, &mut trails);
    for tr in &trails {
        if !matches!(tr.material,1|2|6..=8|10|13|14|16..=19) {
            continue;
        }
        let seed = tr.slot_idx.wrapping_mul(73_856_093) ^ trail_phase.wrapping_mul(19_349_663);
        let sample = |i: u32| noise(seed.wrapping_add(i));
        let ground = probe_terrain_floor(sim, tr.pos);
        let Some(w) = wake(tr, ground, seed) else {
            continue;
        };
        let floor = ground
            .or_else(|| (floor_y > -500.).then_some(floor_y))
            .unwrap_or(-1000.)
            .min(tr.pos.y);
        let mut origin = tr.pos;
        if !w.hot {
            let time = (0.24 + 0.72 * sample(5)) * TRAIL_CADENCE_SECS;
            origin -= tr.vel * time;
            origin.y = origin.y.max(floor + w.start * 0.25);
            if submerged_contact(sim, origin, origin) {
                continue;
            }
        }
        queue.push(GpuParticle::new(
            origin,
            w.drift,
            w.life,
            w.start,
            w.end,
            floor,
            1.66,
            w.colour,
            if w.hot {
                ParticleArchetype::DebrisTrail
            } else {
                ParticleArchetype::GroundDust
            },
            ParticleBlend::AlphaLit,
            if w.hot { 3.0 } else { 1.46 },
            0.,
            seed,
        ));
        if w.hot && sample(23) < 0.48 {
            queue.push(GpuParticle::new(
                tr.pos,
                tr.vel * 0.35 + Vec3::new(sample(3) - 0.5, 0.5, sample(7) - 0.5) * 6.0,
                0.28 + sample(11) * 0.22,
                0.32,
                0.12,
                floor,
                0.35,
                [9.5, 4.8, 1.2, 0.90],
                ParticleArchetype::HotSpark,
                ParticleBlend::Additive,
                5.5,
                0.35,
                seed.wrapping_add(17),
            ));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_molten_debris_smokes_aloft_and_soil_velocities_must_lift_dust() {
        let mut f = FlyingFragmentTrail {
            pos: Vec3::new(5300., 278., 3900.),
            vel: Vec3::new(18., 52., -36.),
            radius: 1.55,
            material: 1,
            slot_idx: 23,
        };
        let seed = u32::MAX;
        for mat in [1, 2, 6, 7, 8, 10, 17, 18, 19] {
            f.material = mat;
            let base = wake(&f, Some(276.), seed).unwrap();
            let top = wake(&f, Some(270.), seed).unwrap();
            assert!(top.colour[3] < base.colour[3]);
            assert!(!base.hot && base.end > base.start && base.life < 0.7);
            assert!(wake(&f, Some(260.), seed).is_none());
            assert!(wake(&f, None, seed).is_none());
            f.vel.y = -52.;
            assert!(wake(&f, Some(276.), seed).is_none());
            f.vel.y = 52.;
        }
        for mat in [0, 3, 4, 5, 9, 11, 12, 15, 20] {
            f.material = mat;
            assert!(wake(&f, Some(276.), seed).is_none());
        }
        for mat in [13, 14, 16] {
            f.material = mat;
            let trail = wake(&f, None, seed).unwrap();
            assert!(
                trail.hot && trail.drift.is_finite() && trail.start > 0. && trail.end > trail.start
            );
        }
    }
}
