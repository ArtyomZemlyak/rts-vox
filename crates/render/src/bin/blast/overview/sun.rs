//! Track lost ground in the same columns that feed the distant view. The
//! lighting cache is derived from occupancy and is never part of a save.

use modding::ground_survey::PITCH;
use render::{
    gas::{solar::Relight, GasInput},
    ground_survey::GroundSurvey,
};
use std::sync::Arc;
use voxel::world::World;

const CENTRE: u32 = PITCH / 2;
// A saved game does not replay the edits which created its craters. Examine a
// slice of the survey each frame. Untouched chunks need no occupancy lookup.
const LOAD_SAMPLES: usize = 65536;
const LOAD_CUTS: usize = 48;
const RAYS: usize = 256;

#[derive(Default)]
pub(super) struct State {
    map: Option<Arc<GroundSurvey>>,
    next: usize,
    light: Option<Relight>,
}

fn surface_loss(world: &World, x: u32, z: u32, y: u32) -> u16 {
    let Some(ci) = y.checked_sub(1).and_then(|at| world.chunk_of(x, at, z)) else {
        return 0;
    };
    if world.chunk_fresh(ci) {
        return 0;
    }
    let mut top = y;
    while top > 0 && !world.solid(x, top - 1, z) {
        top -= 1;
    }
    (y - top) as u16
}

// The distant grid has a different pitch and samples at its own centre.
// Return the survey centre covered by this half-open interval, if any.
fn centre(cell: u32, step: u32) -> Option<u32> {
    let start = cell * step;
    let x = start / PITCH * PITCH + CENTRE;
    let x = if x < start { x + PITCH } else { x };
    (x < start + step).then_some(x)
}

impl State {
    pub(super) fn begin(&mut self, world: &World, gas: &GasInput) {
        let map = gas
            .ground_survey
            .as_ref()
            .filter(|s| s.size == [world.nx, world.nz] && Relight::supports(s));
        let Some(map) = map else {
            *self = Self::default();
            return;
        };
        let [nx, nz] = map.grid();
        let count = (nx * nz) as usize;
        if !self.map.as_ref().is_some_and(|s| Arc::ptr_eq(s, map)) {
            self.map = Some(map.clone());
            self.light = None;
            self.next = if world.touched_chunks() == 0 {
                count
            } else {
                0
            };
        }
        let mut cuts = 0;
        let end = (self.next + LOAD_SAMPLES).min(count);
        while self.next < end {
            let i = self.next;
            self.next += 1;
            let x = (i as u32 % nx) * PITCH + CENTRE;
            let z = (i as u32 / nx) * PITCH + CENTRE;
            if self.sample(world, x, z) {
                cuts += 1;
                if cuts == LOAD_CUTS {
                    break;
                }
            }
        }
    }

    pub(super) fn dirty(&mut self, world: &World, q: [u32; 2], step: u32) {
        if self.map.is_none() {
            return;
        }
        // distant::grid is at most 7 dm for an authored survey.
        debug_assert!((1..=PITCH).contains(&step));
        if let [Some(x), Some(z)] = q.map(|cell| centre(cell, step)) {
            self.sample(world, x, z);
        }
    }

    fn sample(&mut self, world: &World, x: u32, z: u32) -> bool {
        let Some(map) = self.map.as_ref() else {
            return false;
        };
        let Some([_, _, lo, hi]) = map.cell(x as i32, z as i32, 0) else {
            return false;
        };
        let y = u32::from(u16::from_le_bytes([lo, hi]));
        let lost = surface_loss(world, x, z, y);
        if lost == 0 && self.light.is_none() {
            return false;
        }
        let idx = (z / PITCH * map.grid()[0] + x / PITCH) as usize;
        self.light
            .get_or_insert_with(|| Relight::new(map.clone()))
            .change(idx, lost);
        lost != 0
    }

    pub(super) fn publish(&mut self, gas: &mut GasInput) {
        gas.sun_rows = self.light.as_mut().map(|light| {
            light.work(RAYS);
            light.rows()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel::world::{Edit, Generator};

    struct Plateau;
    impl Generator for Plateau {
        fn material(&self, _x: u32, y: u32, _z: u32) -> u16 {
            u16::from(y < 37)
        }
    }

    #[test]
    fn actual_centres_are_visited_once_even_on_non_dividing_distant_grids() {
        for step in 4..=7 {
            let from_columns: Vec<_> = (0..10000u32.div_ceil(step))
                .filter_map(|cell| centre(cell, step))
                .collect();
            let expected: Vec<_> = (CENTRE..10000).step_by(PITCH as usize).collect();
            assert_eq!(from_columns, expected);
        }
    }

    #[test]
    fn intact_roof_committed_loss_restore_and_refill_follow_occupancy() {
        let mut world = World::new(64, 64, 64, 128, Box::new(Plateau));
        let loss = |w: &World| surface_loss(w, 8, 24, 37);
        assert_eq!(loss(&world), 0);
        world.queue_edit(Edit::dig(8, 21, 24));
        world.flush();
        assert_eq!(loss(&world), 0); // Sealed cavity.
        for y in 29..37 {
            world.queue_edit(Edit::dig(8, y, 24));
        }
        assert_eq!(loss(&world), 0);
        world.flush();
        assert_eq!(loss(&world), 8); // Crosses a chunk boundary.
        assert_eq!(surface_loss(&world, 24, 24, 37), 0);
        assert_eq!(surface_loss(&world, 8, 24, 0), 0);
        assert_eq!(surface_loss(&world, 8, 24, 65), 0);
        let mut blob = fx::blob::Blob::new();
        world.save(&mut blob);
        world.restore_pristine();
        assert_eq!(loss(&world), 0);
        assert!(world.load(&mut fx::blob::Scan::new(&blob.v)));
        assert_eq!(loss(&world), 8);
        for y in 29..37 {
            world.queue_edit(Edit::put(8, y, 24, 1));
        }
        world.flush();
        assert_eq!(loss(&world), 0);
    }
}
