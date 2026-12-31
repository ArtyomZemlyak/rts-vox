//! Offline A/B of the surface response to a single contact. The fixture
//! exercises the actual water-entry detector. The simulation, atmosphere,
//! materials and wind stay fixed while the response advances at 20 Hz.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Ring,
    Flux,
    Pair,
}

const SAMPLES: usize = 72;
const LEAD: usize = 5;

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Self::Ring => "ring",
            Self::Flux => "flux",
            Self::Pair => "pair",
        }
    }

    // One loading of the same world is important even when the wind is
    // stopped. Coincident leaf cards can win different depth ties on reload.
    fn sample(self, captured: usize) -> Option<(bool, usize)> {
        let (flux, local) = match self {
            Self::Ring => (false, captured),
            Self::Flux => (true, captured),
            Self::Pair if captured < SAMPLES => (false, captured),
            Self::Pair if captured < 2 * SAMPLES => (true, captured - SAMPLES),
            Self::Pair => return None,
        };
        Some((flux, local.checked_sub(LEAD)?))
    }
}

pub(super) struct Settings {
    cell: [u16; 3],
    mode: Mode,
}

impl Settings {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let mut fields = text.split(',');
        let mut coord = || fields.next()?.parse::<u16>().ok().filter(|n| *n <= 16384);
        let cell = [coord()?, coord()?, coord()?];
        let mode = match fields.next()? {
            "flux" => Mode::Flux,
            "ring" => Mode::Ring,
            "pair" => Mode::Pair,
            _ => return None,
        };
        (cell[1] > 0 && fields.next().is_none()).then_some(Self { cell, mode })
    }

    pub(super) fn requires_spatial_aa(&self) -> bool {
        self.mode == Mode::Pair
    }

    pub(super) fn accepts(&self, count: usize, fixed_camera: bool, temporal: bool) -> bool {
        match self.mode {
            Mode::Pair => count == 2 * SAMPLES && fixed_camera && !temporal,
            _ => count >= LEAD + 1,
        }
    }

    pub(super) fn contact(self, sim: &BlastRange) -> Option<Probe> {
        let [x, y, z] = self.cell.map(f32::from);
        let from = Vec3::new(x + 0.5, y + 0.5, z + 0.5);
        let mut effects = fire::Effects::default();
        if !effects.water_entry(sim, from, from - Vec3::Y, 0.0) {
            return None;
        }
        let at = effects.shell_splashes(0.0).next()?.at;
        println!("WATER_CONTACT mode={} pos={at:?}", self.mode.label());
        Some(Probe {
            effects,
            mode: self.mode,
        })
    }
}

#[derive(Resource)]
pub(super) struct Probe {
    effects: fire::Effects,
    mode: Mode,
}

impl Probe {
    pub(super) fn publish(
        &self,
        scene: &Scene,
        gas: &mut GasInput,
        waves: &mut render::gas::water_waves::Player,
    ) {
        gas.optical_reference = self.mode == Mode::Pair;
        let Some((flux, tick)) = self.mode.sample(scene.captured) else {
            gas.params.ripples.fill(Vec4::ZERO);
            gas.water_waves = default();
            waves.reset();
            return;
        };
        let age = tick as f32 / sim_core::TICKS_PER_SECOND as f32;
        self.effects
            .publish_surface(&scene.sim, &mut gas.params, age);
        gas.water_waves = if flux {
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
fn paired_contact_has_two_identical_ages_and_an_independent_preroll() {
    assert!(Settings::parse("3716,312,4151,pair").is_some());
    for i in 0..SAMPLES {
        assert_eq!(Mode::Pair.sample(i), Mode::Ring.sample(i));
        assert_eq!(Mode::Pair.sample(i + SAMPLES), Mode::Flux.sample(i));
    }
    assert_eq!(Mode::Pair.sample(4), None);
    assert_eq!(Mode::Pair.sample(5), Some((false, 0)));
    assert_eq!(Mode::Pair.sample(69), Some((false, 64)));
    assert_eq!(Mode::Pair.sample(76), None);
    assert_eq!(Mode::Pair.sample(77), Some((true, 0)));
    assert_eq!(Mode::Pair.sample(141), Some((true, 64)));
    assert_eq!(Mode::Pair.sample(144), None);
    let pair = Settings::parse("3716,312,4151,pair").unwrap();
    assert!(pair.accepts(144, true, false));
    assert!(!pair.accepts(145, true, false));
    assert!(!pair.accepts(143, true, false));
    assert!(!pair.accepts(144, false, false));
    assert!(!pair.accepts(144, true, true));
    let flux = Settings::parse("3716,312,4151,flux").unwrap();
    assert!(flux.accepts(6, false, true));
    assert!(!flux.accepts(5, true, false));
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
