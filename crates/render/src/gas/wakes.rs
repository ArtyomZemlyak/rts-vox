//! The shallow-water step exports one compact optical record per cell into the
//! tail of the existing ground buffer. The public GPU handle permits writes to
//! the wake pages only. No extra sampled texture or full-screen post pass.
use super::*;
use bevy::prelude::Resource;

pub const SIDE: usize = 256;
const STRIDE: usize = 4 + SIDE * SIDE;
const WORDS: usize = 2 * STRIDE;
// Round up to a storage-buffer offset alignment, leaving the ground, contact
// waves and sky masks at their old addresses. The optical reader uses the tail.
const BASE: usize = (sky_mask::BASE + sky_mask::WORDS).next_multiple_of(64);
pub(super) const TOTAL_BYTES: u64 = ((BASE + WORDS) * 4) as u64;

/// Replay diagnostic. The storage buffer only permits copy-out when requested.
pub fn profiling() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("RTS_VOX_PROFILE_WAKE").as_deref() == Ok("1"))
}

#[derive(Clone, Resource)]
pub struct WakeField(pub(super) Buffer);

impl WakeField {
    pub fn binding(&self) -> BindingResource<'_> {
        BindingResource::Buffer(BufferBinding {
            buffer: &self.0,
            offset: (BASE * 4) as u64,
            size: std::num::NonZeroU64::new((4 * WORDS) as u64),
        })
    }
    pub fn id(&self) -> BufferId {
        self.0.id()
    }

    /// Retire both headers on a scene change or when leaving the optical path.
    pub fn clear(&self, queue: &RenderQueue) {
        for ring in 0..2 {
            queue.write_buffer(&self.0, ((BASE + ring * STRIDE) * 4) as u64, &[0u8; 16]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn water_wake_table_is_disjoint_and_matches_both_stages() {
        assert!(BASE >= sky_mask::BASE + sky_mask::WORDS);
        assert_eq!((BASE * 4) % 256, 0);
        assert_eq!(TOTAL_BYTES as usize, BASE * 4 + 2 * STRIDE * 4);
        let step = include_str!("../bin/blast/water_sim.wgsl");
        let optics = include_str!("../water_optics.wgsl");
        for shader in [step, optics] {
            assert!(shader.contains(&format!("const WAKE_STRIDE:u32={STRIDE}u;")));
            assert!(shader.contains("0x57414b45u"));
        }
        assert!(step.contains("pack4x8snorm"));
        assert!(optics.contains("unpack4x8snorm"));
        assert!(!step.contains("@fragment"));
        assert!(optics.contains("wake.xy"));
        assert!(optics.contains("wake.z"));
    }
}
