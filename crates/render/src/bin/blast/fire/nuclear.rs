//! Strategic cloud silhouette, independent of gas solver resolution and damage.
//!
//! The mushroom cap, rising stem, ground Mach-stem dust skirt, fireball core, and
//! supersonic Wilson condensation dome are rendered via GPU analytical volumetric
//! raymarching (`render::nuclear_volume`), retiring the legacy CPU `49x57x49`
//! voxelizer while keeping `shock` ground-damage wave rings and `illumination` intact.
use super::*;
#[path = "nuclear/cloud.rs"]
mod cloud;
#[path = "nuclear/shock.rs"]
mod shock;
pub(super) use shock::Front as ShockFront;
#[path = "nuclear/volume.rs"]
mod volume;

pub(super) const CAP: usize = render::nuclear_volume::MAX_NUCLEAR_CLOUDS;
pub(super) const LIFE: f32 = render::nuclear_volume::NUCLEAR_LIFE_SECS;

/// Separate lift and lateral roll-out: a rising fireball becomes a mushroom
/// over several seconds instead of revealing its final silhouette at birth.
#[derive(Clone, Copy)]
struct Development {
    height: f32,
    crown: f32,
}
impl Development {
    fn at(age: f32) -> Self {
        let lift = (age - 0.35).max(0.0);
        let grow = 1.0 - (-lift * 0.34).exp();
        Self {
            height: 70.0 + 1600.0 * grow + age * 12.0,
            crown: smooth01((age - 1.8) / 4.2),
        }
    }
    fn fireball_height(self) -> f32 {
        self.height * (0.72 + self.crown * 0.28)
    }
}

pub(super) struct Illumination {
    pub colour: [f32; 3],
    pub intensity: f32,
    pub height: f32,
}

/// A short white pulse, a growing luminous ball, then cooling. Share its
/// position with the visible fireball instead of leaving a light in the stem.
pub(super) fn illumination(age: f32) -> Illumination {
    let age = age.max(0.0);
    let thermal = smooth01(age / 0.30) * (1.0 - smooth01((age - 0.6) / 4.9));
    Illumination {
        colour: Vec3::new(1.0, 0.94, 0.78)
            .lerp(Vec3::new(1.0, 0.38, 0.075), smooth01(age / 1.4))
            .to_array(),
        intensity: if age < 5.5 {
            80_000_000_000.0 * (-age * 18.0).exp() + 32_000_000_000.0 * thermal * thermal
        } else {
            0.0
        },
        height: Development::at(age).fireball_height(),
    }
}

/// Publishes active nuclear detonations into the Main-World [`NuclearVolumetricState`]
/// consumed by the GPU raymarched mushroom cloud & Wilson condensation dome pass.
pub(super) fn sync_volumetric(
    state: &mut render::nuclear_volume::NuclearVolumetricState,
    effects: &Effects,
    now: f32,
) {
    state.set_events(effects.nuclear.iter().filter_map(|&(at, born)| {
        let reach = effects
            .nuclear_fronts
            .iter()
            .find(|f| f.at == at && f.born == born)
            .map_or(render::nuclear_volume::REFERENCE_YIELD_RADIUS, |f| {
                f.reach_world()
            });
        cloud::volumetric_event(at, born, now, reach)
    }));
}

pub(super) fn append(buf: &mut MeshBuf, effects: &Effects, now: f32, smoke: bool) {
    if !smoke {
        // Fireball and glowing crown fissures are raymarched on GPU by `nuclear_volume.wgsl`.
        return;
    }
    for &(at, born) in &effects.nuclear {
        let front = effects
            .nuclear_fronts
            .iter()
            .find(|f| f.at == at && f.born == born);
        append_one_shock(buf, born, now, front, effects.nuclear_pixel);
    }
}

pub(super) fn append_smoke(
    buf: &mut MeshBuf,
    effects: &Effects,
    now: f32,
    pool: Option<&bevy::tasks::TaskPool>,
) {
    let active = effects
        .nuclear
        .iter()
        .filter(|(_, born)| now - born < LIFE)
        .count();
    let Some(pool) = pool.filter(|p| p.thread_num() > 1 && active > 1) else {
        append(buf, effects, now, true);
        return;
    };
    let mut chunks = pool.scope(|scope| {
        for (index, &(at, born)) in effects.nuclear.iter().enumerate() {
            let front = effects
                .nuclear_fronts
                .iter()
                .find(|f| f.at == at && f.born == born);
            scope.spawn(async move {
                let mut part = MeshBuf::default();
                append_one_shock(&mut part, born, now, front, effects.nuclear_pixel);
                (index, part)
            });
        }
    });
    chunks.sort_unstable_by_key(|(index, _)| *index);
    let vertices: usize = chunks.iter().map(|(_, part)| part.pos.len()).sum();
    let indices: usize = chunks.iter().map(|(_, part)| part.idx.len()).sum();
    buf.pos.reserve(vertices);
    buf.nrm.reserve(vertices);
    buf.col.reserve(vertices);
    buf.idx.reserve(indices);
    for (_, mut part) in chunks {
        let base = buf.pos.len() as u32;
        buf.pos.append(&mut part.pos);
        buf.nrm.append(&mut part.nrm);
        buf.col.append(&mut part.col);
        buf.idx.extend(part.idx.into_iter().map(|i| i + base));
    }
}

fn append_one_shock(
    buf: &mut MeshBuf,
    born: f32,
    now: f32,
    front: Option<&ShockFront>,
    pixel: f32,
) {
    let age = (now - born).max(0.0);
    if age >= LIFE {
        return;
    }
    let fade = 1.0 - smooth01((age - 17.0) / 9.0);
    if let Some(front) = front {
        shock::append(buf, front, now, fade, pixel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use render::nuclear_volume::{evaluate_nuclear_stage, NuclearVolumetricState};

    #[test]
    fn nuclear_light_has_a_short_white_pulse_then_cools_with_its_fireball() {
        assert!(illumination(0.0).intensity > illumination(0.3).intensity);
        assert!(illumination(0.3).intensity > illumination(0.12).intensity);
        let mut previous = illumination(0.3).intensity;
        for step in 3..=60 {
            let age = step as f32 * 0.1;
            let sample = illumination(age);
            assert!(sample.intensity <= previous * 1.00001);
            assert_eq!(sample.height, Development::at(age).fireball_height());
            assert!(sample
                .colour
                .iter()
                .all(|c| c.is_finite() && (0.0..=1.0).contains(c)));
            previous = sample.intensity;
        }
        assert_eq!(illumination(5.5).intensity, 0.0);
        assert!(illumination(0.0).colour[1] > illumination(2.0).colour[1]);
    }

    #[test]
    fn cooled_cloud_keeps_volumetric_smoke_without_lingering_orange_fireballs() {
        let mut effects = Effects::default();
        effects.nuclear_cloud(Vec3::ZERO, 0.0, 2048.0);
        let mut hot = MeshBuf::default();
        let mut smoke = MeshBuf::default();
        append(&mut hot, &effects, 8.0, false);
        append(&mut smoke, &effects, 8.0, true);
        // Legacy CPU 49x57x49 voxelizer is retired; without observed ground shock edits, CPU meshes are empty.
        assert!(hot.is_empty() && smoke.is_empty());
        assert_eq!(illumination(8.0).intensity, 0.0);

        let mut vol = NuclearVolumetricState::default();
        sync_volumetric(&mut vol, &effects, 8.0);
        assert_eq!(vol.events.len(), 1);
        let st = evaluate_nuclear_stage(
            vol.events[0].origin,
            vol.events[0].age,
            vol.events[0].yield_radius,
            vol.events[0].seed,
        );
        assert_eq!(st.fireball_heat, 0.0, "cooled cloud must have zero fireball emission");
        assert!(st.fade > 0.9 && st.cap_height > 1500.0);
    }

    #[test]
    fn gpu_volumetric_cloud_replaces_cpu_voxelizer_across_all_stages() {
        let mut effects = Effects::default();
        effects.nuclear_cloud(Vec3::ZERO, 0.0, 2048.0);
        let mut vol = NuclearVolumetricState::default();
        for age in [0.6, 2.0, 6.0, 12.0, 24.0] {
            let mut cpu_hot = MeshBuf::default();
            let mut cpu_smoke = MeshBuf::default();
            append(&mut cpu_hot, &effects, age, false);
            append(&mut cpu_smoke, &effects, age, true);
            assert!(cpu_hot.is_empty(), "CPU fireball voxelizer must stay retired at age={age}");
            assert!(
                cpu_smoke.is_empty(),
                "CPU 49x57x49 cloud voxelizer must stay retired at age={age}"
            );

            sync_volumetric(&mut vol, &effects, age);
            assert_eq!(vol.events.len(), 1);
            let st = evaluate_nuclear_stage(
                vol.events[0].origin,
                vol.events[0].age,
                vol.events[0].yield_radius,
                vol.events[0].seed,
            );
            assert!(st.bounds_radius.is_finite() && st.bounds_radius > 0.0);
            assert!(st.fade > 0.0 && st.fade <= 1.0);
        }
    }

    #[test]
    fn cloud_has_a_broad_cap_tall_stem_wilson_dome_and_finite_lifetime() {
        let mut effects = Effects::default();
        effects.nuclear_cloud(Vec3::ZERO, 0.0, 2048.0);
        let mut vol = NuclearVolumetricState::default();

        // Early supersonic Wilson condensation dome peak.
        sync_volumetric(&mut vol, &effects, 0.7);
        let early = evaluate_nuclear_stage(
            vol.events[0].origin,
            vol.events[0].age,
            vol.events[0].yield_radius,
            vol.events[0].seed,
        );
        assert!(early.wilson_strength > 0.9 && early.wilson_radius > 500.0);

        // Mature mushroom cloud at 8.0 s: tall stem and broad toroidal cap.
        sync_volumetric(&mut vol, &effects, 8.0);
        let mature = evaluate_nuclear_stage(
            vol.events[0].origin,
            vol.events[0].age,
            vol.events[0].yield_radius,
            vol.events[0].seed,
        );
        assert!(mature.cap_height > 1500.0);
        assert!(mature.torus_major_r + mature.torus_minor_r > 650.0);
        assert!(mature.stem_waist_radius > 50.0 && mature.stem_base_radius > mature.stem_waist_radius);
        assert_eq!(mature.wilson_strength, 0.0);

        // Expired at LIFE.
        sync_volumetric(&mut vol, &effects, LIFE);
        assert!(vol.events.is_empty());
    }

    #[test]
    fn crown_rolls_out_after_the_initial_fireball_and_remains_finite_through_fade() {
        assert_eq!(Development::at(0.0).crown, 0.0);
        assert_eq!(Development::at(1.8).crown, 0.0);
        assert!(Development::at(3.0).crown < 0.25);
        assert_eq!(Development::at(6.0).crown, 1.0);

        let mut effects = Effects::default();
        effects.nuclear_cloud(Vec3::ZERO, 0.0, 2048.0);
        let mut widths = Vec::new();
        let mut vol = NuclearVolumetricState::default();
        for age in [1.0, 3.0, 6.0, 12.0] {
            sync_volumetric(&mut vol, &effects, age);
            let st = evaluate_nuclear_stage(
                vol.events[0].origin,
                vol.events[0].age,
                vol.events[0].yield_radius,
                vol.events[0].seed,
            );
            widths.push(st.torus_major_r + st.torus_minor_r);
        }
        assert!(widths[0] < widths[1], "{widths:?}");
        assert!(widths[1] < widths[2], "{widths:?}");
        assert!(widths[2] < widths[3], "{widths:?}");

        for age in [
            0.0, 0.1, 0.5, 1.0, 2.0, 4.0, 6.0, 8.5, 9.0, 12.0, 18.0, 25.9, 26.0,
        ] {
            sync_volumetric(&mut vol, &effects, age);
            if age < LIFE {
                assert_eq!(vol.events.len(), 1);
                let st = evaluate_nuclear_stage(
                    vol.events[0].origin,
                    vol.events[0].age,
                    vol.events[0].yield_radius,
                    vol.events[0].seed,
                );
                assert!(st.cap_height.is_finite() && st.cap_radius.is_finite());
                assert!(st.bounds_radius.is_finite() && st.fade.is_finite());
            } else {
                assert!(vol.events.is_empty());
            }
        }
    }
}
