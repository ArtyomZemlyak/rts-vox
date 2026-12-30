//! Reuse the same screen-size decision for wind ticks and orthographic pans.
//! Camera culling is deliberately absent. Shadows and ray instances can
//! still depend on any off-screen plant that owns its mesh.
use super::{Entity, MAX_PROPS, Transform};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Pose([u32; 3], [u32; 4]);

impl Pose {
    pub(super) fn of(camera: &Transform) -> Self {
        Self(
            camera.translation.to_array().map(f32::to_bits),
            camera.rotation.to_array().map(f32::to_bits),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key {
    // Only the scattered orthographic classifier has neither a distance
    // term nor history-dependent crown demotion. A camera cut bypasses
    // the cache anyway. Keep the exact pose for every other projection.
    pub(super) pose: Option<Pose>,
    pub(super) viewport_px: u32,
    pub(super) projection: u32,
    pub(super) perspective: bool,
    pub(super) generation: Option<u64>,
    pub(super) props: u64,
    pub(super) owners: u64,
    pub(super) cost: [usize; 3],
    pub(super) count: usize,
}

#[derive(Default)]
pub(super) struct WindRows {
    // None selects the original linear ECS traversal. Never keep a partial list.
    limit: Option<usize>,
    rows: Vec<Entity>,
}

impl WindRows {
    pub(super) fn rebuild(&mut self, total: usize) {
        self.rows.clear();
        // Random entity lookups only make sense for a sparse subset.
        self.limit = Some(total.min(MAX_PROPS) / 8);
    }

    #[inline]
    pub(super) fn include(&mut self, entity: Entity) {
        let Some(limit) = self.limit else { return };
        if self.rows.len() < limit {
            self.rows.push(entity);
        } else {
            self.rows.clear();
            self.limit = None;
        }
    }

    pub(super) fn sparse(&self) -> Option<&[Entity]> {
        self.limit.map(|_| self.rows.as_slice())
    }
}

// Optional operation counts, not a timer. Only the animation query is
// counted. Comparison assumes the same publication and camera-cut inputs.
#[derive(Default)]
pub(super) struct Probe {
    previous: Option<Pose>,
    frames: u64,
    rebuilds: u64,
    pans: u64,
    sparse: u64,
    visits: u64,
    previous_visits: u64,
}

impl Probe {
    pub(super) fn enabled() -> Option<Self> {
        std::env::var_os("RTS_VOX_FOREST_WIND")
            .is_some_and(|v| v == "1")
            .then(Self::default)
    }

    pub(super) fn record(
        &mut self,
        pose: Pose,
        total: usize,
        reuse: bool,
        same_tick: bool,
        sparse: Option<usize>,
    ) {
        let pan = self
            .previous
            .replace(pose)
            .is_some_and(|p| reuse && p != pose);
        let rows = total as u64;
        let rebuilt = !reuse;
        let wind = reuse && !same_tick;
        self.frames += 1;
        self.rebuilds += u64::from(rebuilt);
        self.pans += u64::from(pan);
        self.sparse += u64::from(wind && sparse.is_some());
        self.visits += if rebuilt {
            2 * rows
        } else if wind {
            sparse.unwrap_or(total) as u64
        } else {
            0
        };
        self.previous_visits += if rebuilt || pan {
            2 * rows
        } else if wind {
            rows
        } else {
            0
        };
        if self.frames == 1
            || self.frames % 120 == 0
            || (pan && self.pans == 1)
            || (wind && sparse.is_some() && self.sparse == 1)
        {
            eprintln!(
                "FOREST_WIND samples={} rebuilds={} reused_pose={} sparse_ticks={} rows={} prior_rows_est={} plants={total}",
                self.frames,
                self.rebuilds,
                self.pans,
                self.sparse,
                self.visits,
                self.previous_visits
            );
        }
    }
}

#[cfg(test)]
#[path = "forest_motion_tests.rs"]
mod tests;
