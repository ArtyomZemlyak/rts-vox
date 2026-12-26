//! Horizontal no-dig areas used by both the estimator and the working face.
//! A sampling pass takes one list of nearby exclusions, never a global scan
//! per probe. Creating, moving or removing a hopper changes this list even
//! when the underlying voxels do not change.
use super::{
    is_protected_structure, region_margin, BlastRange, BUILDING_SAFETY_PAD,
    GREBEN_BAY_SAFETY_RADIUS, HOPPER_SAFETY_RADIUS,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DigExclusion {
    // Inclusive horizontal bounds. Round keep-outs are centred in the box.
    lo: [i32; 2],
    hi: [i32; 2],
    round: bool,
}

impl DigExclusion {
    fn rectangle(lo: [i32; 2], hi: [i32; 2], pad: i32) -> Self {
        Self {
            lo: lo.map(|n| n.saturating_sub(pad)),
            hi: hi.map(|n| n.saturating_add(pad)),
            round: false,
        }
    }

    fn circle(pos: [i32; 2], radius: i64) -> Self {
        Self {
            round: true,
            ..Self::rectangle(pos, pos, radius as i32)
        }
    }

    pub(super) fn contains(&self, x: i32, z: i32) -> bool {
        if x < self.lo[0] || x > self.hi[0] || z < self.lo[1] || z > self.hi[1] {
            return false;
        }
        if !self.round {
            return true;
        }
        let r = (self.hi[0] - self.lo[0]) / 2;
        let dx = x - self.lo[0] - r;
        let dz = z - self.lo[1] - r;
        dx * dx + dz * dz <= r * r
    }

    fn intersects(&self, lo: [i32; 2], hi: [i32; 2]) -> bool {
        (0..2).all(|i| self.hi[i] >= lo[i] && self.lo[i] < hi[i])
    }
}

impl BlastRange {
    // Replica worlds can still own the previous sim snapshot. The current
    // published layout is authoritative even when the last rail is gone.
    fn rail_foundations(&self) -> Option<&crate::blast::rail::clearance::Index> {
        if self.is_replica() {
            self.published_rail.as_ref().map(|r| r.foundations.as_ref())
        } else {
            self.rails.as_ref().map(|r| r.foundations.as_ref())
        }
    }

    pub(super) fn inside_dig_margin(&self, x: i32, z: i32) -> bool {
        let margin = region_margin();
        x >= margin
            && z >= margin
            && x < self.size[0] as i32 - margin
            && z < self.size[2] as i32 - margin
    }

    fn building_and_hopper_exclusions(&self) -> impl Iterator<Item = DigExclusion> + '_ {
        let buildings = self
            .units
            .iter()
            .enumerate()
            .filter(|(_, u)| u.status.alive && is_protected_structure(u.kind))
            .flat_map(move |(id, u)| {
                let mut guards = [None; 3];
                let (lo, hi) = u.bounds();
                guards[0] = Some(DigExclusion::rectangle(
                    [lo[0], lo[2]],
                    [hi[0], hi[2]],
                    BUILDING_SAFETY_PAD + voxel::unit::CRAWLER_BORE_RADIUS,
                ));
                if let Some(bays) = self.greben_crawler_bays(id) {
                    for (dst, bay) in guards[1..].iter_mut().zip(bays) {
                        *dst = Some(DigExclusion::circle(bay, GREBEN_BAY_SAFETY_RADIUS));
                    }
                }
                guards.into_iter().flatten()
            });
        let hoppers = self
            .raw_hoppers()
            .iter()
            .filter(|h| h.alive)
            .map(|h| DigExclusion::circle([h.pos[0], h.pos[2]], HOPPER_SAFETY_RADIUS));
        buildings.chain(hoppers)
    }

    /// Footprints affecting survey estimates in the half-open rectangle.
    /// An exact comparison also detects a change to an unloading bay without
    /// relying on a terrain edit or on the visual silhouette of the building.
    pub fn survey_exclusions(
        &self,
        lo: [i32; 2],
        hi: [i32; 2],
    ) -> impl Iterator<Item = DigExclusion> + '_ {
        // Keep both sides' rail beds out of autonomous quarry plans, as
        // for the other permanent structures. Deliberate fire is unaffected.
        let tracks = self
            .rail_foundations()
            .into_iter()
            .flat_map(|map| map.entries())
            .map(|b| DigExclusion {
                lo: b.lo,
                hi: b.hi,
                round: false,
            });
        self.building_and_hopper_exclusions()
            .chain(tracks)
            .filter(move |g| g.intersects(lo, hi))
    }

    pub(super) fn column_safe_for_region_dig(&self, x: i32, z: i32) -> bool {
        self.inside_dig_margin(x, z)
            && !self
                .rail_foundations()
                .is_some_and(|map| map.protects(x, z, None))
            && !self
                .building_and_hopper_exclusions()
                .any(|g| g.contains(x, z))
    }
}
