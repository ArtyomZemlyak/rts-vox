//! Only rebuild the expensive tomography for changes to its source area.
//! A distant explosion and a passing truck do not change a geological seam.
use super::BlastRange;
use sim_core::blast::economy::mining_region::DigExclusion;

fn exclusions(sim: &BlastRange, pos: [i32; 2], r: i32) -> impl Iterator<Item = DigExclusion> + '_ {
    sim.survey_exclusions(pos.map(|n| n - r), pos.map(|n| n + r + 1))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Foundation {
    lo: [i32; 3],
    hi: [i32; 3],
}

impl Foundation {
    fn contains(self, x: i32, z: i32, pad: i32) -> bool {
        x >= self.lo[0] - pad
            && x <= self.hi[0] + pad
            && z >= self.lo[2] - pad
            && z <= self.hi[2] + pad
    }
}

fn nearby(
    sim: &BlastRange,
    [x, z]: [i32; 2],
    radius: i32,
) -> impl Iterator<Item = Foundation> + '_ {
    sim.units.iter().filter_map(move |u| {
        if !u.status.alive || !u.kind.emplacement() {
            return None;
        }
        let (lo, hi) = u.bounds();
        let base = Foundation { lo, hi };
        base.contains(x, z, radius + 14).then_some(base)
    })
}

fn digest(world: &voxel::World, [x, z]: [i32; 2], r: i32) -> u64 {
    // Include both outermost columns and the full height of an edited tile.
    world.domain_state_digest([x - r, 0, z - r], [x + r + 1, i32::MAX, z + r + 1])
}

/// The cursor reticle needs only footprints, never the geological digest.
pub(super) struct Foundations(Vec<Foundation>);

impl Foundations {
    pub(super) fn new(sim: &BlastRange, pos: [i32; 2], radius: i32) -> Self {
        Self(nearby(sim, pos, radius).collect())
    }

    pub(super) fn ground<'a>(&'a self, sim: &'a BlastRange) -> Ground<'a> {
        Ground {
            sim,
            bases: &self.0,
        }
    }
}

/// Charges a time slot even if an epoch changed outside the beacon.
/// Polling a complete T2 column range every frame would scale with all combat.
pub(super) fn scan_due(next: &mut f32, age: f32, immediate: bool) -> bool {
    if !immediate && age < *next {
        return false;
    }
    *next = age + 0.25;
    true
}

pub(super) struct Domain {
    epoch: u64,
    contents: u64,
    clearances: Vec<DigExclusion>,
    bases: Foundations,
}

impl Domain {
    pub(super) fn new(sim: &BlastRange, pos: [i32; 2], radius: i32) -> Self {
        Self {
            epoch: sim.world.mutation_epoch(),
            contents: digest(&sim.world, pos, radius),
            clearances: exclusions(sim, pos, radius).collect(),
            bases: Foundations::new(sim, pos, radius),
        }
    }

    pub(super) fn refresh(&mut self, sim: &BlastRange, pos: [i32; 2], radius: i32) -> bool {
        let mut changed = false;
        if self.epoch != sim.world.mutation_epoch() {
            self.epoch = sim.world.mutation_epoch();
            let next = digest(&sim.world, pos, radius);
            changed = next != self.contents;
            self.contents = next;
        }
        // Raw hoppers and the protected bays beside a warehouse can
        // change the available ore without changing its visual geometry.
        if !self
            .clearances
            .iter()
            .copied()
            .eq(exclusions(sim, pos, radius))
        {
            self.clearances.clear();
            self.clearances.extend(exclusions(sim, pos, radius));
            changed = true;
        }
        if !self.bases.0.iter().copied().eq(nearby(sim, pos, radius)) {
            self.bases.0.clear();
            self.bases.0.extend(nearby(sim, pos, radius));
            return true;
        }
        changed
    }

    pub(super) fn ground<'a>(&'a self, sim: &'a BlastRange) -> Ground<'a> {
        self.bases.ground(sim)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Ground<'a> {
    pub sim: &'a BlastRange,
    bases: &'a [Foundation],
}

impl Ground<'_> {
    pub(super) fn ceiling(self, x: i32, z: i32) -> i32 {
        let mut cap = sim_core::blast::motion::floor(&self.sim.world, x, z);
        for &base in self.bases {
            if base.contains(x, z, 8) {
                cap = cap.min(base.lo[1]);
            }
        }
        cap.max(1)
    }

    pub(super) fn tall_structure(self, x: i32, z: i32) -> bool {
        self.bases
            .iter()
            .any(|b| b.hi[1] - b.lo[1] >= 40 && b.contains(x, z, 14))
    }
}

/// Changes that affect vertex colours. Radius and tier changes replace the mesh
/// and explicitly drop the last stamp, even if the scanner is paused.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pulse {
    pub slice: super::Slice,
    pub wave: f32,
    pub reveal: f32,
    pub flicker: u32,
    pub still: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel::{Edit, Generator, World};

    struct Stone;

    impl Generator for Stone {
        fn material(&self, _: u32, _: u32, _: u32) -> u16 {
            3
        }
    }

    #[test]
    fn unrelated_edits_still_spend_the_poll_slot_and_calibration_can_interrupt() {
        let mut next = 0.0;
        let polls = (0..256)
            .filter(|&frame| scan_due(&mut next, frame as f32 / 256.0, false))
            .collect::<Vec<_>>();
        assert_eq!(polls, [0, 64, 128, 192]);
        assert!(scan_due(&mut next, 0.99, true));
        assert!(scan_due(&mut next, 0.99, true));
        assert!(!scan_due(&mut next, 1.0, false));
        assert!(scan_due(&mut next, 1.25, false));
    }

    #[test]
    fn beacon_reads_only_local_tiles_and_includes_far_rim_at_all_heights() {
        let mut world = World::new(192, 64, 192, 16, Box::new(Stone));
        let stamp = |w: &World| digest(w, [32, 32], 32);
        let old = stamp(&world);
        world.queue_edit(Edit::put(159, 4, 159, 0));
        world.flush();
        assert_eq!(stamp(&world), old);
        world.queue_edit(Edit::put(64, 63, 32, 0));
        world.flush();
        assert_ne!(stamp(&world), old);
    }
}
