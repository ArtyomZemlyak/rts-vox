use voxel::{collapse::CollapseLayer, World};

/// Resource ceilings for decoding one physical range snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotLimits {
    pub encoded_bytes: usize,
    /// Dense, dimension-driven world storage rebuilt from the saved layout.
    pub world_allocation_bytes: u64,
}

impl SnapshotLimits {
    /// Large enough for the stock kilometre battle and its edited snapshots.
    pub const DEFAULT: Self = Self {
        encoded_bytes: 512 * 1024 * 1024,
        world_allocation_bytes: 8 * 1024 * 1024 * 1024,
    };

    pub(super) fn check_world(self, size: [u32; 3]) -> Result<(), SnapshotDecodeError> {
        let bytes = World::base_allocation_bytes(size)
            .zip(CollapseLayer::base_allocation_bytes(size))
            .and_then(|(world, collapse)| world.checked_add(collapse))
            .ok_or(SnapshotDecodeError::InvalidSnapshot)?;
        if bytes > self.world_allocation_bytes {
            return Err(SnapshotDecodeError::WorldTooLarge {
                bytes,
                limit: self.world_allocation_bytes,
            });
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotDecodeError {
    InputTooLarge { bytes: u64, limit: u64 },
    WorldTooLarge { bytes: u64, limit: u64 },
    InvalidSnapshot,
    InvalidCheckpoint,
}

impl std::fmt::Display for SnapshotDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::InputTooLarge { bytes, limit } => {
                write!(f, "snapshot input needs {bytes} bytes, limit is {limit}")
            }
            Self::WorldTooLarge { bytes, limit } => {
                write!(f, "snapshot world needs {bytes} bytes, limit is {limit}")
            }
            Self::InvalidSnapshot => f.write_str("invalid physical snapshot"),
            Self::InvalidCheckpoint => f.write_str("invalid command checkpoint"),
        }
    }
}

impl std::error::Error for SnapshotDecodeError {}
