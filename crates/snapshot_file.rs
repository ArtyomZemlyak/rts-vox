//! File I/O shared by the snapshot consumers outside the simulation library.
use sim_core::blast::SnapshotDecodeError;
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

#[derive(Debug)]
pub(crate) enum ReadError {
    Io(io::Error),
    Decode(SnapshotDecodeError),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Decode(error) => error.fmt(f),
        }
    }
}

pub(crate) fn read_file(path: &Path, limit: usize) -> Result<Vec<u8>, ReadError> {
    let file = File::open(path).map_err(ReadError::Io)?;
    let len = file.metadata().map_err(ReadError::Io)?.len();
    read_bounded(file, len, limit as u64)
}

fn read_bounded(reader: impl Read, len: u64, limit: u64) -> Result<Vec<u8>, ReadError> {
    let too_large = |bytes| ReadError::Decode(SnapshotDecodeError::InputTooLarge { bytes, limit });
    if len > limit {
        return Err(too_large(len));
    }
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(ReadError::Io)?;
    if bytes.len() as u64 > limit {
        return Err(too_large(bytes.len() as u64));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_decode_limits_bound_files_and_readers_with_stale_metadata() {
        let path = std::env::temp_dir().join(format!(
            "{}-snapshot-limit-{}.bin",
            env!("CARGO_PKG_NAME"),
            std::process::id(),
        ));
        std::fs::write(&path, [1, 2, 3, 4]).unwrap();
        let exact = read_file(&path, 4);
        let oversized = read_file(&path, 3);
        std::fs::remove_file(path).unwrap();
        assert_eq!(exact.unwrap(), [1, 2, 3, 4]);
        assert!(matches!(
            oversized,
            Err(ReadError::Decode(SnapshotDecodeError::InputTooLarge { bytes: 4, limit: 3 }))
        ));

        let mut grew: &[u8] = &[1, 2, 3, 4, 5];
        assert!(matches!(
            read_bounded(&mut grew, 2, 3),
            Err(ReadError::Decode(SnapshotDecodeError::InputTooLarge { bytes: 4, limit: 3 }))
        ));
        assert_eq!(grew, &[5]);
    }
}
