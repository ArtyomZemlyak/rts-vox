//! Offline A/B of the surface response to a single contact. The fixture
//! exercises the actual water-entry detector. The simulation, atmosphere,
//! materials and wind stay fixed while the response advances at 20 Hz.
use super::*;

pub(super) struct Settings {
    cell: [u16; 3],
    flux: bool,
}

impl Settings {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let mut fields = text.split(',');
        let mut coord = || fields.next()?.parse::<u16>().ok().filter(|n| *n <= 16384);
        let cell = [coord()?, coord()?, coord()?];
        let flux = match fields.next()? {
            "flux" => true,
            "ring" => false,
            _ => return None,
        };
        (cell[1] > 0 && fields.next().is_none()).then_some(Self { cell, flux })
    }

    pub(super) fn contact(self, sim: &BlastRange) -> Option<Probe> {
        let [x, y, z] = self.cell.map(f32::from);
        let from = Vec3::new(x + 0.5, y + 0.5, z + 0.5);
        let mut effects = fire::Effects::default();
        if !effects.water_entry(sim, from, from - Vec3::Y, 0.0) {
            return None;
        }
        let at = effects.shell_splashes(0.0).next()?.at;
        println!(
            "WATER_CONTACT mode={} pos={at:?}",
            if self.flux { "flux" } else { "ring" }
        );
        Some(Probe {
            effects,
            flux: self.flux,
        })
    }
}

#[derive(Resource)]
pub(super) struct Probe {
    effects: fire::Effects,
    flux: bool,
}

impl Probe {
    pub(super) fn publish(
        &self,
        scene: &Scene,
        gas: &mut GasInput,
        waves: &mut render::gas::water_waves::Player,
    ) {
        let Some(tick) = scene.captured.checked_sub(5) else {
            gas.params.ripples.fill(Vec4::ZERO);
            gas.water_waves = default();
            waves.reset();
            return;
        };
        let age = tick as f32 / sim_core::TICKS_PER_SECOND as f32;
        self.effects
            .publish_surface(&scene.sim, &mut gas.params, age);
        gas.water_waves = if self.flux {
            waves.sample(
                scene.generation,
                &scene.sim.water,
                age,
                self.effects.shell_splashes(age),
            )
        } else {
            default()
        };
    }
}

#[test]
fn study_requires_a_real_cell_and_known_method() {
    for arg in ["0,1,2,ring", "0,1,2,flux"] {
        assert!(Settings::parse(arg).is_some());
    }
    for arg in [
        "0,0,2,flux",
        "-1,2,0,flux",
        "0,1,2",
        "0,1,2,other",
        "0,1,2,ring,3",
        "19000,1,2,flux",
    ] {
        assert!(Settings::parse(arg).is_none());
    }
}
