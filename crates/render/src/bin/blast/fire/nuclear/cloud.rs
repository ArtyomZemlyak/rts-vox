//! Analytical volumetric nuclear mushroom descriptor bridge.
//!
//! Retires the legacy per-frame CPU `49x57x49` voxelizer (`Volume` + 40 ellipsoids +
//! `Folds` tables) in favour of GPU raymarched analytical SDF/FBM volumetrics with
//! poloidal vortex curl advection and supersonic Wilson condensation dome
//! (`render::nuclear_volume`).
use super::*;

/// Poloidal toroidal roll offset used by both analytical GPU advection and kinematic tests.
///
/// Across the top of the mushroom cap (`phase = pi/2`) the roll travels outward (`+x`);
/// at the overhanging outer rim (`phase = pi`) it turns downward (`-y`).
#[cfg(test)]
pub(super) fn roll_offset(phase: f32, radius: f32) -> Vec2 {
    Vec2::new(-phase.cos(), phase.sin() * 0.85) * radius
}

/// Deterministic per-detonation seed from world origin and birth time.
pub(super) fn detonation_seed(at: Vec3, born: f32) -> u32 {
    let mut h = at.x.to_bits().wrapping_mul(73_856_093)
        ^ at.y.to_bits().wrapping_mul(19_349_663)
        ^ at.z.to_bits().wrapping_mul(83_492_791)
        ^ born.to_bits().wrapping_mul(2_654_435_761);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^ (h >> 16)
}

/// Builds the lightweight GPU volumetric descriptor for one active strategic detonation.
pub(super) fn volumetric_event(
    at: Vec3,
    born: f32,
    now: f32,
    reach: f32,
) -> Option<render::nuclear_volume::NuclearCloudEvent> {
    let age = (now - born).max(0.0);
    if !age.is_finite() || age >= LIFE {
        return None;
    }
    Some(render::nuclear_volume::NuclearCloudEvent {
        origin: at,
        age,
        yield_radius: reach.max(256.0),
        seed: detonation_seed(at, born),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crown_convection_moves_outward_over_the_top_and_down_at_the_rim() {
        let top = std::f32::consts::FRAC_PI_2;
        assert!(roll_offset(top + 0.01, 1.0).x > roll_offset(top - 0.01, 1.0).x);
        let rim = std::f32::consts::PI;
        assert!(roll_offset(rim + 0.01, 1.0).y < roll_offset(rim - 0.01, 1.0).y);
    }

    #[test]
    fn volumetric_event_tracks_active_stages_and_expires_at_life() {
        let ev = volumetric_event(Vec3::new(100.0, 16.0, 200.0), 1.0, 3.5, 2048.0)
            .expect("active detonation");
        assert_eq!(ev.origin, Vec3::new(100.0, 16.0, 200.0));
        assert!((ev.age - 2.5).abs() < 1e-5);
        assert_eq!(ev.yield_radius, 2048.0);
        assert_eq!(
            ev.seed,
            detonation_seed(Vec3::new(100.0, 16.0, 200.0), 1.0)
        );
        assert!(volumetric_event(Vec3::ZERO, 0.0, LIFE, 2048.0).is_none());
    }
}
