//! External binary asset pack loaders for Phase 3 fleet delivery:
//! - `FLPK v1` (`assets/packs/fleet.vpak`): indexed external `.vxm` container with
//!   header/bounds validation, streaming trailer SHA-256 verification on open, and
//!   per-entry SHA-256 verification on read.
//! - `FPBR v1` (`assets/packs/faction_pbr.vpak`): Shared 10-layer CC0 Faction PBR
//!   `D2Array` bank (albedo BC7_SRGB, normal BC5_UNORM, ORM BC7_UNORM) + 2D grime
//!   mask (BC7_UNORM), with software `bc::expand` fallback and a deterministic
//!   10-layer 16x16 procedural fallback for headless/CI tests.

use super::pbr_cut;
use super::polygon::{bc, qoi::{self, MipMode, QoiImage}};
use crate::gas::terrain_pbr::sha256;
use bevy::{
    asset::RenderAssetUsages,
    image::Image,
    render::render_resource::{
        Extent3d, TextureDataOrder, TextureDimension, TextureFormat, TextureViewDescriptor,
        TextureViewDimension,
    },
};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
};

pub const FLPK_MAGIC: &[u8; 4] = b"FLPK";
pub const FLPK_VERSION: u32 = 1;
pub const FLPK_HEADER_BYTES: usize = 32;
pub const FLPK_ENTRY_BYTES: usize = 80;
pub const FLPK_MAX_ENTRY_BYTES: usize = 64 * 1024 * 1024;

pub const FPBR_MAGIC: &[u8; 4] = b"FPBR";
pub const FPBR_VERSION: u32 = 1;
pub const FPBR_LAYERS: u32 = 10;
pub const FPBR_HEADER_BYTES: usize = 32;
pub const FPBR_SECTION_COUNT: usize = 4;
pub const FPBR_DIR_BYTES: usize = FPBR_SECTION_COUNT * 8;

pub const HFX1_MAGIC: &[u8; 4] = b"HFX1";
pub const HFX1_VERSION: u32 = 1;
pub const HFX1_HEADER_BYTES: usize = 32;
pub const HFX1_SECTION_COUNT: usize = 6;
pub const HFX1_DIR_BYTES: usize = HFX1_SECTION_COUNT * 8;

pub const TRAILER_BYTES: usize = 32;

const ENV_FLEET_VPAK: &str = "RTS_VOX_FLEET_VPAK";
const ENV_FACTION_PBR_VPAK: &str = "RTS_VOX_FACTION_PBR_VPAK";
const ENV_HERO_FX_VPAK: &str = "RTS_VOX_HERO_FX_VPAK";

/// Incremental FIPS 180-4 SHA-256 hasher (zero external Cargo dependencies) so
/// large `fleet.vpak` containers verify their trailer digest without loading
/// hundreds of megabytes into resident memory.
struct Sha256 {
    h: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    fn new() -> Self {
        Self {
            h: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c,
                0x1f83d9ab, 0x5be0cd19,
            ],
            buf: [0; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn compress(h: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[4 * i],
                block[4 * i + 1],
                block[4 * i + 2],
                block[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(Self::K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (dst, add) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *dst = dst.wrapping_add(add);
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                Self::compress(&mut self.h, &block);
                self.buf_len = 0;
            }
        }
        let mut chunks = data.chunks_exact(64);
        for chunk in &mut chunks {
            Self::compress(&mut self.h, chunk.try_into().unwrap());
        }
        let rem = chunks.remainder();
        if !rem.is_empty() {
            self.buf[..rem.len()].copy_from_slice(rem);
            self.buf_len = rem.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let mut pad = [0u8; 128];
        pad[..self.buf_len].copy_from_slice(&self.buf[..self.buf_len]);
        pad[self.buf_len] = 0x80;
        let total_blocks = if self.buf_len < 56 { 1 } else { 2 };
        let bit_len = self.total_len.wrapping_mul(8);
        pad[total_blocks * 64 - 8..total_blocks * 64].copy_from_slice(&bit_len.to_be_bytes());
        for b in 0..total_blocks {
            Self::compress(&mut self.h, pad[b * 64..(b + 1) * 64].try_into().unwrap());
        }
        let mut out = [0u8; 32];
        for (i, word) in self.h.into_iter().enumerate() {
            out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

fn read_u32(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
}

fn read_u64(bytes: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap())
}

fn search_roots() -> Vec<PathBuf> {
    let mut roots = Vec::with_capacity(6);
    roots.push(PathBuf::new()); // CWD
    if let Ok(exe) = std::env::current_exe() {
        if let Some(mut dir) = exe.parent() {
            roots.push(dir.to_path_buf());
            for _ in 0..3 {
                if let Some(parent) = dir.parent() {
                    roots.push(parent.to_path_buf());
                    dir = parent;
                } else {
                    break;
                }
            }
        }
    }
    roots.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(".."));
    roots
}

fn pack_candidate_paths(env_var: &str, filename: &str) -> Vec<PathBuf> {
    let rel = Path::new("assets").join("packs").join(filename);
    let mut paths = Vec::with_capacity(10);
    if let Ok(explicit) = std::env::var(env_var) {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            paths.push(PathBuf::from(trimmed));
        }
    }
    for root in search_roots() {
        paths.push(if root.as_os_str().is_empty() {
            rel.clone()
        } else {
            root.join(&rel)
        });
    }
    for var in ["RTS_VOX_ASSET_CACHE", "RTS_VOX_ASSET_DIR"] {
        if let Ok(root) = std::env::var(var) {
            let trimmed = root.trim();
            if !trimmed.is_empty() {
                paths.push(Path::new(trimmed).join("packs").join(filename));
            }
        }
    }
    paths
}

// ---------------------------------------------------------------------------
// FLPK v1 — External `.vxm` fleet pack container
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlpkError {
    Io(String),
    TooShort,
    BadMagic,
    BadVersion(u32),
    BadFlags(u32),
    BadReserved,
    DirectoryOverflow,
    InvalidKey,
    DuplicateKey(String),
    InvalidBounds,
    BadTrailerSha256,
    BadEntrySha256(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FlpkEntry {
    offset: u64,
    length: u64,
    sha256: [u8; 32],
}

/// Validated `FLPK v1` directory handle backed by an external file on disk.
#[derive(Debug, Clone)]
pub struct FleetPack {
    path: PathBuf,
    entries: BTreeMap<String, FlpkEntry>,
}

fn parse_flpk_header_and_dir(
    header: &[u8; FLPK_HEADER_BYTES],
    file_len: u64,
) -> Result<(usize, u64, u64), FlpkError> {
    if file_len < (FLPK_HEADER_BYTES + TRAILER_BYTES) as u64 {
        return Err(FlpkError::TooShort);
    }
    if &header[0..4] != FLPK_MAGIC {
        return Err(FlpkError::BadMagic);
    }
    let version = read_u32(header, 4);
    if version != FLPK_VERSION {
        return Err(FlpkError::BadVersion(version));
    }
    let entry_count = read_u32(header, 8) as usize;
    let flags = read_u32(header, 12);
    if flags != 0 {
        return Err(FlpkError::BadFlags(flags));
    }
    if header[16..32].iter().any(|&b| b != 0) {
        return Err(FlpkError::BadReserved);
    }
    let dir_bytes = (entry_count as u64)
        .checked_mul(FLPK_ENTRY_BYTES as u64)
        .ok_or(FlpkError::DirectoryOverflow)?;
    let dir_end = (FLPK_HEADER_BYTES as u64)
        .checked_add(dir_bytes)
        .ok_or(FlpkError::DirectoryOverflow)?;
    let payload_end = file_len
        .checked_sub(TRAILER_BYTES as u64)
        .ok_or(FlpkError::TooShort)?;
    if dir_end > payload_end {
        return Err(FlpkError::DirectoryOverflow);
    }
    Ok((entry_count, dir_end, payload_end))
}

fn parse_flpk_entries(
    dir_buf: &[u8],
    entry_count: usize,
    dir_end: u64,
    payload_end: u64,
) -> Result<BTreeMap<String, FlpkEntry>, FlpkError> {
    let mut entries = BTreeMap::new();
    for i in 0..entry_count {
        let rec = &dir_buf[i * FLPK_ENTRY_BYTES..(i + 1) * FLPK_ENTRY_BYTES];
        let raw_key = &rec[0..32];
        let end = raw_key.iter().position(|&b| b == 0).unwrap_or(32);
        if end == 0 || raw_key[end..].iter().any(|&b| b != 0) {
            return Err(FlpkError::InvalidKey);
        }
        let key = std::str::from_utf8(&raw_key[..end])
            .map_err(|_| FlpkError::InvalidKey)?
            .to_owned();
        let offset = read_u64(rec, 32);
        let length = read_u64(rec, 40);
        let mut digest = [0u8; 32];
        digest.copy_from_slice(&rec[48..80]);
        let end_off = offset.checked_add(length).ok_or(FlpkError::InvalidBounds)?;
        if offset < dir_end
            || length == 0
            || length > FLPK_MAX_ENTRY_BYTES as u64
            || end_off > payload_end
        {
            return Err(FlpkError::InvalidBounds);
        }
        if entries
            .insert(
                key.clone(),
                FlpkEntry {
                    offset,
                    length,
                    sha256: digest,
                },
            )
            .is_some()
        {
            return Err(FlpkError::DuplicateKey(key));
        }
    }
    Ok(entries)
}

impl FleetPack {
    fn open_directory(
        path: &Path,
    ) -> Result<
        (
            File,
            [u8; FLPK_HEADER_BYTES],
            Vec<u8>,
            u64,
            u64,
            BTreeMap<String, FlpkEntry>,
        ),
        FlpkError,
    > {
        let mut file = File::open(path).map_err(|e| FlpkError::Io(e.to_string()))?;
        let file_len = file
            .metadata()
            .map_err(|e| FlpkError::Io(e.to_string()))?
            .len();
        if file_len < (FLPK_HEADER_BYTES + TRAILER_BYTES) as u64 {
            return Err(FlpkError::TooShort);
        }

        let mut header = [0u8; FLPK_HEADER_BYTES];
        file.read_exact(&mut header)
            .map_err(|e| FlpkError::Io(e.to_string()))?;
        let (entry_count, dir_end, payload_end) = parse_flpk_header_and_dir(&header, file_len)?;

        let dir_len = usize::try_from(dir_end - FLPK_HEADER_BYTES as u64)
            .map_err(|_| FlpkError::DirectoryOverflow)?;
        let mut dir_buf = vec![0u8; dir_len];
        file.read_exact(&mut dir_buf)
            .map_err(|e| FlpkError::Io(e.to_string()))?;
        let entries = parse_flpk_entries(&dir_buf, entry_count, dir_end, payload_end)?;
        Ok((file, header, dir_buf, dir_end, payload_end, entries))
    }

    /// Fast open for normal game startup: validates header magic, version, flags,
    /// reserved bytes, entry count, directory bounds, and all entry records without
    /// streaming the entire multi-GB payload through SHA-256. Each entry still
    /// verifies its own per-entry SHA-256 digest when read via `read_entry`.
    pub fn open_fast(path: impl AsRef<Path>) -> Result<Self, FlpkError> {
        let path = path.as_ref().to_path_buf();
        let (_, _, _, _, _, entries) = Self::open_directory(&path)?;
        Ok(Self { path, entries })
    }

    /// Open and validate an `FLPK v1` pack from disk using fast header/directory
    /// validation; per-entry SHA-256 is verified on every `read_entry` decode.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, FlpkError> {
        Self::open_fast(path)
    }

    /// Full integrity open: validates header, directory, bounds, and streaming
    /// full-file trailer SHA-256 verification (used by `--verify-packs` and tests).
    pub fn open_verified(path: impl AsRef<Path>) -> Result<Self, FlpkError> {
        let path = path.as_ref().to_path_buf();
        let (mut file, header, dir_buf, dir_end, payload_end, entries) =
            Self::open_directory(&path)?;

        // Stream-hash `[0 .. payload_end]` and verify 32-byte SHA-256 trailer.
        let mut hasher = Sha256::new();
        hasher.update(&header);
        hasher.update(&dir_buf);
        let mut remaining = payload_end - dir_end;
        let mut chunk = vec![0u8; 64 * 1024];
        while remaining > 0 {
            let want = (remaining as usize).min(chunk.len());
            file.read_exact(&mut chunk[..want])
                .map_err(|e| FlpkError::Io(e.to_string()))?;
            hasher.update(&chunk[..want]);
            remaining -= want as u64;
        }
        let mut trailer = [0u8; TRAILER_BYTES];
        file.read_exact(&mut trailer)
            .map_err(|e| FlpkError::Io(e.to_string()))?;
        if hasher.finalize() != trailer {
            return Err(FlpkError::BadTrailerSha256);
        }

        Ok(Self { path, entries })
    }

    pub fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Read one entry by key, validating its per-entry SHA-256 digest before returning.
    pub fn read_entry(&self, key: &str) -> Result<Option<Box<[u8]>>, FlpkError> {
        let Some(&entry) = self.entries.get(key) else {
            return Ok(None);
        };
        let len = usize::try_from(entry.length).map_err(|_| FlpkError::InvalidBounds)?;
        let mut file = File::open(&self.path).map_err(|e| FlpkError::Io(e.to_string()))?;
        file.seek(SeekFrom::Start(entry.offset))
            .map_err(|e| FlpkError::Io(e.to_string()))?;
        let mut buf = vec![0u8; len];
        file.read_exact(&mut buf)
            .map_err(|e| FlpkError::Io(e.to_string()))?;
        if sha256(&buf) != entry.sha256 {
            return Err(FlpkError::BadEntrySha256(key.to_owned()));
        }
        Ok(Some(buf.into_boxed_slice()))
    }
}

/// Validate an in-memory `FLPK v1` buffer and return `(key -> payload slice)`.
pub fn parse_flpk_slice(bytes: &[u8]) -> Result<BTreeMap<String, &[u8]>, FlpkError> {
    let file_len = bytes.len() as u64;
    if bytes.len() < FLPK_HEADER_BYTES + TRAILER_BYTES {
        return Err(FlpkError::TooShort);
    }
    let header: &[u8; FLPK_HEADER_BYTES] = bytes[..FLPK_HEADER_BYTES].try_into().unwrap();
    let (entry_count, dir_end, payload_end) = parse_flpk_header_and_dir(header, file_len)?;
    let dir_end_usize = usize::try_from(dir_end).map_err(|_| FlpkError::DirectoryOverflow)?;
    let payload_end_usize =
        usize::try_from(payload_end).map_err(|_| FlpkError::DirectoryOverflow)?;
    let entries = parse_flpk_entries(
        &bytes[FLPK_HEADER_BYTES..dir_end_usize],
        entry_count,
        dir_end,
        payload_end,
    )?;
    if sha256(&bytes[..payload_end_usize]) != bytes[payload_end_usize..] {
        return Err(FlpkError::BadTrailerSha256);
    }
    let mut out = BTreeMap::new();
    for (key, entry) in entries {
        let start = entry.offset as usize;
        let end = start + entry.length as usize;
        let slice = &bytes[start..end];
        if sha256(slice) != entry.sha256 {
            return Err(FlpkError::BadEntrySha256(key));
        }
        out.insert(key, slice);
    }
    Ok(out)
}

static VERIFY_FLEET_PACK: AtomicBool = AtomicBool::new(false);
static FLEET_PACK: OnceLock<Option<FleetPack>> = OnceLock::new();

/// Opt into full-file trailer SHA-256 verification when `fleet.vpak` is opened
/// (used by `--verify-packs`). Normal launches use fast header/directory open
/// and rely on per-entry SHA-256 verification in `FleetPack::read_entry`.
pub fn set_verify_fleet_pack(verify: bool) {
    VERIFY_FLEET_PACK.store(verify, Ordering::Relaxed);
}

/// Immediately verify the active `fleet.vpak` with full-file trailer SHA-256
/// (used by `--verify-packs`), caching the verified handle on success.
pub fn verify_default_fleet_pack() -> Result<Option<(PathBuf, usize)>, (PathBuf, FlpkError)> {
    set_verify_fleet_pack(true);
    for path in pack_candidate_paths(ENV_FLEET_VPAK, "fleet.vpak") {
        if !path.is_file() {
            continue;
        }
        return match FleetPack::open_verified(&path) {
            Ok(pack) => {
                let count = pack.len();
                bevy::log::info!(
                    "Verified fleet.vpak at {} ({} entries, full trailer SHA-256)",
                    path.display(),
                    count
                );
                let _ = FLEET_PACK.set(Some(pack));
                Ok(Some((path, count)))
            }
            Err(err) => Err((path, err)),
        };
    }
    Ok(None)
}

fn open_default_fleet_pack() -> Option<FleetPack> {
    let verify = VERIFY_FLEET_PACK.load(Ordering::Relaxed);
    for path in pack_candidate_paths(ENV_FLEET_VPAK, "fleet.vpak") {
        if !path.is_file() {
            continue;
        }
        let result = if verify {
            FleetPack::open_verified(&path)
        } else {
            FleetPack::open_fast(&path)
        };
        match result {
            Ok(pack) => {
                bevy::log::info!(
                    "Opened fleet.vpak at {} ({} entries, mode={})",
                    path.display(),
                    pack.len(),
                    if verify { "verified" } else { "fast" }
                );
                return Some(pack);
            }
            Err(err) => {
                bevy::log::error!(
                    "Rejecting corrupt/invalid fleet.vpak at {}: {:?}",
                    path.display(),
                    err
                );
            }
        }
    }
    None
}

fn cached_fleet_pack() -> Option<&'static FleetPack> {
    FLEET_PACK.get_or_init(open_default_fleet_pack).as_ref()
}

fn disk_vxm_path(key: &str) -> Option<PathBuf> {
    if key.is_empty() || key.contains('\\') || key.starts_with('/') {
        return None;
    }
    let mut rel = PathBuf::from("data").join("asset-studio").join("foundry");
    for seg in key.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return None;
        }
        rel.push(seg);
    }
    rel.push("model.vxm");
    for root in search_roots() {
        let candidate = if root.as_os_str().is_empty() {
            rel.clone()
        } else {
            root.join(&rel)
        };
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Fast availability check: `true` if `key` is indexed in the validated `fleet.vpak`
/// or present on disk at `data/asset-studio/foundry/<key>/model.vxm`.
pub fn has_fleet_vxm(key: &str) -> bool {
    if let Some(pack) = cached_fleet_pack() {
        if pack.contains(key) {
            return true;
        }
    }
    disk_vxm_path(key).is_some()
}

/// Load a Foundry `.vxm` payload by key (`"Tank"`, `"SkobaDrone/compact"`, etc.):
/// tries validated `fleet.vpak` first; if absent/unreadable, falls back to reading
/// `data/asset-studio/foundry/<key>/model.vxm` from disk; returns `None` if neither exists.
pub fn load_fleet_vxm(key: &str) -> Option<Box<[u8]>> {
    if let Some(pack) = cached_fleet_pack() {
        match pack.read_entry(key) {
            Ok(Some(bytes)) => return Some(bytes),
            Ok(None) => {}
            Err(err) => {
                bevy::log::error!(
                    "Rejecting corrupt fleet.vpak entry '{}': {:?}",
                    key,
                    err
                );
                return None;
            }
        }
    }
    let path = disk_vxm_path(key)?;
    match std::fs::read(&path) {
        Ok(bytes) if !bytes.is_empty() && bytes.len() <= FLPK_MAX_ENTRY_BYTES => {
            Some(bytes.into_boxed_slice())
        }
        Ok(_) => None,
        Err(err) => {
            bevy::log::error!(
                "Failed reading fallback VXM '{}' at {}: {}",
                key,
                path.display(),
                err
            );
            None
        }
    }
}

// ---------------------------------------------------------------------------
// FPBR v1 — Shared 10-layer CC0 Faction PBR Bank
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FpbrError {
    TooShort,
    BadMagic,
    BadVersion(u32),
    BadLayerCount(u32),
    BadSide(u32),
    BadGrimeSide(u32),
    BadFlags(u32),
    BadReserved,
    BadSectionBounds(usize),
    BadSha256,
    InvalidKtx2(&'static str),
}

/// Decoded Shared Faction PBR textures ready to register in `Assets<Image>`
/// and bind into `ArmorExt` v2 (`@binding(103..=107)`).
pub struct FactionPbrSet {
    pub side: u32,
    pub grime_side: u32,
    pub albedo: Image,
    pub normal: Image,
    pub orm: Image,
    pub grime: Image,
    pub loaded: bool,
}

static SW_BC_MIP_CAP_LOGGED: AtomicBool = AtomicBool::new(false);

/// Software-BC mip-1 cap (`N09`): when the GPU lacks hardware `TEXTURE_COMPRESSION_BC`,
/// drop mip 0 of a BC5/BC7 texture before CPU expansion so software-expanded textures
/// upload starting at mip 1 (`0.5x` per side = `-75%` VRAM and `-75%` CPU decode work),
/// preventing multi-gigabyte OOM on 8 GB GPUs and iGPUs.
pub fn expand_bc_software_capped(image: &mut Image) {
    let is_bc = matches!(
        image.texture_descriptor.format,
        TextureFormat::Bc5RgUnorm
            | TextureFormat::Bc7RgbaUnorm
            | TextureFormat::Bc7RgbaUnormSrgb
    );
    if !is_bc {
        return;
    }
    let w = image.texture_descriptor.size.width;
    let h = image.texture_descriptor.size.height;
    let mips = image.texture_descriptor.mip_level_count;
    if w >= 8 && h >= 8 && mips > 1 {
        let layers = image.texture_descriptor.size.depth_or_array_layers.max(1) as usize;
        let level0_blocks = layers * (w as usize).div_ceil(4) * (h as usize).div_ceil(4);
        let level0_bytes = level0_blocks * 16;
        if let Some(data) = image.data.as_mut() {
            if data.len() > level0_bytes {
                if !SW_BC_MIP_CAP_LOGGED.swap(true, Ordering::Relaxed) {
                    bevy::log::warn!(
                        "Software BC fallback active (no hardware TEXTURE_COMPRESSION_BC): capping BC5/BC7 textures to mip 1 (0.5x per side, -75% VRAM)"
                    );
                }
                data.drain(..level0_bytes);
                image.texture_descriptor.size.width = (w >> 1).max(1);
                image.texture_descriptor.size.height = (h >> 1).max(1);
                image.texture_descriptor.mip_level_count = mips - 1;
            }
        }
    }
    bc::expand(image);
}

fn configure_d2_array_view(image: &mut Image) {
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        ..Default::default()
    });
    image.sampler = crate::tex::tile_sampler();
    image.asset_usage = RenderAssetUsages::RENDER_WORLD;
}

impl FactionPbrSet {
    /// Parse, SHA-256 verify, and decode an `FPBR v1` `.vpak` buffer.
    pub fn parse(bytes: &[u8]) -> Result<Self, FpbrError> {
        let min_len = FPBR_HEADER_BYTES + FPBR_DIR_BYTES + TRAILER_BYTES;
        if bytes.len() < min_len {
            return Err(FpbrError::TooShort);
        }
        if &bytes[0..4] != FPBR_MAGIC {
            return Err(FpbrError::BadMagic);
        }
        let version = read_u32(bytes, 4);
        if version != FPBR_VERSION {
            return Err(FpbrError::BadVersion(version));
        }
        let layers = read_u32(bytes, 8);
        if layers != FPBR_LAYERS {
            return Err(FpbrError::BadLayerCount(layers));
        }
        let side = read_u32(bytes, 12);
        if !side.is_power_of_two() || !(16..=4096).contains(&side) {
            return Err(FpbrError::BadSide(side));
        }
        let grime_side = read_u32(bytes, 16);
        if !grime_side.is_power_of_two() || !(16..=4096).contains(&grime_side) {
            return Err(FpbrError::BadGrimeSide(grime_side));
        }
        let flags = read_u32(bytes, 20);
        if flags != 0 {
            return Err(FpbrError::BadFlags(flags));
        }
        if bytes[24..32].iter().any(|&b| b != 0) {
            return Err(FpbrError::BadReserved);
        }

        let dir_end = FPBR_HEADER_BYTES + FPBR_DIR_BYTES;
        let payload_end = bytes.len() - TRAILER_BYTES;
        let mut sections = [(0usize, 0usize); FPBR_SECTION_COUNT];
        for (i, slot) in sections.iter_mut().enumerate() {
            let base = FPBR_HEADER_BYTES + i * 8;
            let off = read_u32(bytes, base) as usize;
            let len = read_u32(bytes, base + 4) as usize;
            let end = off.checked_add(len).ok_or(FpbrError::BadSectionBounds(i))?;
            if off < dir_end || len == 0 || end > payload_end {
                return Err(FpbrError::BadSectionBounds(i));
            }
            *slot = (off, end);
        }

        if sha256(&bytes[..payload_end]) != bytes[payload_end..] {
            return Err(FpbrError::BadSha256);
        }

        let s_albedo = &bytes[sections[0].0..sections[0].1];
        let s_normal = &bytes[sections[1].0..sections[1].1];
        let s_orm = &bytes[sections[2].0..sections[2].1];
        let s_grime = &bytes[sections[3].0..sections[3].1];

        bc::valid_array(s_albedo, 146, side, FPBR_LAYERS)
            .ok_or(FpbrError::InvalidKtx2("albedo header/mip"))?;
        bc::valid_array(s_normal, 141, side, FPBR_LAYERS)
            .ok_or(FpbrError::InvalidKtx2("normal header/mip"))?;
        bc::valid_array(s_orm, 145, side, FPBR_LAYERS)
            .ok_or(FpbrError::InvalidKtx2("orm header/mip"))?;

        let mut albedo = bc::decode_array(s_albedo, FPBR_LAYERS, true, true)
            .ok_or(FpbrError::InvalidKtx2("albedo decode"))?;
        let mut normal = bc::decode_array(s_normal, FPBR_LAYERS, false, false)
            .ok_or(FpbrError::InvalidKtx2("normal decode"))?;
        let mut orm = bc::decode_array(s_orm, FPBR_LAYERS, false, true)
            .ok_or(FpbrError::InvalidKtx2("orm decode"))?;
        let grime = bc::decode_2d(s_grime, 145, grime_side, false, true)
            .ok_or(FpbrError::InvalidKtx2("grime decode"))?;

        configure_d2_array_view(&mut albedo);
        configure_d2_array_view(&mut normal);
        configure_d2_array_view(&mut orm);

        Ok(Self {
            side,
            grime_side,
            albedo,
            normal,
            orm,
            grime,
            loaded: true,
        })
    }

    /// Expand BC5/BC7 textures to RGBA8 when the GPU lacks `TEXTURE_COMPRESSION_BC`,
    /// automatically capping to mip 1 (`0.5x` per side = `-75%` VRAM, `N09`).
    pub fn expand_if_needed(&mut self, hardware_bc: bool) {
        if !hardware_bc {
            expand_bc_software_capped(&mut self.albedo);
            expand_bc_software_capped(&mut self.normal);
            expand_bc_software_capped(&mut self.orm);
            expand_bc_software_capped(&mut self.grime);
            self.side = self.albedo.width();
            self.grime_side = self.grime.width();
        }
    }

    /// Deterministic 10-layer 16x16 procedural fallback so headless/CI tests and
    /// missing-pack runs always bind valid `D2Array` + 2D textures.
    pub fn fallback() -> Self {
        // 10 Faction PBR layers matching FPBR v1 contract:
        // 0: MilitaryPaint, 1: GunSteel, 2: BrushedTitanium, 3: AnodizedObsidian,
        // 4: CeramicComposite, 5: IndustrialEnamel, 6: VulcanizedRubber,
        // 7: OxidizedCopper, 8: ArmoredGlass, 9: IndustrialConcreteScorched
        const ALBEDO: [[u8; 4]; 10] = [
            [175, 178, 174, 255],
            [118, 122, 128, 255],
            [172, 176, 182, 255],
            [108, 114, 124, 255],
            [196, 194, 188, 255],
            [184, 182, 178, 255],
            [96, 98, 100, 255],
            [176, 146, 124, 255],
            [110, 130, 148, 255],
            [78, 74, 70, 255],
        ];
        const NORMAL: [[u8; 4]; 10] = [[128, 128, 255, 255]; 10];
        const ORM: [[u8; 4]; 10] = [
            [240, 140, 85, 255],
            [235, 108, 210, 255],
            [242, 92, 224, 255],
            [238, 86, 200, 255],
            [244, 152, 28, 255],
            [242, 118, 46, 255],
            [228, 232, 0, 255],
            [236, 106, 218, 255],
            [250, 26, 0, 255],
            [196, 228, 26, 255],
        ];

        const SIDE: u32 = 16;
        let synth_array = |format: TextureFormat, layers: &[[u8; 4]; 10], vary: bool| -> Image {
            let mips = SIDE.ilog2() + 1;
            let mut data = Vec::new();
            for level in 0..mips {
                let s = (SIDE >> level).max(1);
                for (l, &base) in layers.iter().enumerate() {
                    for y in 0..s {
                        for x in 0..s {
                            let mut px = base;
                            if vary && level == 0 {
                                let h = (x.wrapping_mul(73_856_093)
                                    ^ y.wrapping_mul(19_349_663)
                                    ^ (l as u32).wrapping_mul(83_492_791))
                                    >> 24;
                                let delta = (h as i32 & 15) - 8;
                                for c in 0..3 {
                                    px[c] = (i32::from(px[c]) + delta).clamp(0, 255) as u8;
                                }
                            }
                            data.extend_from_slice(&px);
                        }
                    }
                }
            }
            let mut img = Image::new_uninit(
                Extent3d {
                    width: SIDE,
                    height: SIDE,
                    depth_or_array_layers: FPBR_LAYERS,
                },
                TextureDimension::D2,
                format,
                RenderAssetUsages::RENDER_WORLD,
            );
            img.texture_descriptor.mip_level_count = mips;
            img.data_order = TextureDataOrder::MipMajor;
            img.data = Some(data);
            configure_d2_array_view(&mut img);
            img
        };

        let synth_grime = || -> Image {
            let mips = SIDE.ilog2() + 1;
            let mut data = Vec::new();
            for level in 0..mips {
                let s = (SIDE >> level).max(1);
                for y in 0..s {
                    for x in 0..s {
                        let h = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(2_246_822_519)) >> 24;
                        let r = (72 + (h as i32 & 31)).clamp(0, 255) as u8;
                        let g = (48 + ((x.wrapping_mul(37) & 31) as i32)).clamp(0, 255) as u8;
                        let b = (112 + (((h >> 3) & 31) as i32)).clamp(0, 255) as u8;
                        data.extend_from_slice(&[r, g, b, 255]);
                    }
                }
            }
            let mut img = Image::new_uninit(
                Extent3d {
                    width: SIDE,
                    height: SIDE,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                TextureFormat::Rgba8Unorm,
                RenderAssetUsages::RENDER_WORLD,
            );
            img.texture_descriptor.mip_level_count = mips;
            img.data = Some(data);
            img.sampler = crate::tex::tile_sampler();
            img
        };

        Self {
            side: SIDE,
            grime_side: SIDE,
            albedo: synth_array(TextureFormat::Rgba8UnormSrgb, &ALBEDO, true),
            normal: synth_array(TextureFormat::Rgba8Unorm, &NORMAL, false),
            orm: synth_array(TextureFormat::Rgba8Unorm, &ORM, false),
            grime: synth_grime(),
            loaded: false,
        }
    }
}

/// Load `assets/packs/faction_pbr.vpak` (`FPBR v1`) from disk without BC expansion
/// (useful on background loader threads before `hardware_bc` is queried); falls
/// back cleanly to `FactionPbrSet::fallback()` if absent or corrupt.
pub fn load_faction_pbr_compressed() -> FactionPbrSet {
    for path in pack_candidate_paths(ENV_FACTION_PBR_VPAK, "faction_pbr.vpak") {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        match FactionPbrSet::parse(&bytes) {
            Ok(set) => {
                bevy::log::info!(
                    "Loaded faction_pbr.vpak from {} ({}x{}, grime {}x{})",
                    path.display(),
                    set.side,
                    set.side,
                    set.grime_side,
                    set.grime_side,
                );
                return set;
            }
            Err(err) => {
                bevy::log::error!(
                    "Rejecting corrupt/invalid faction_pbr.vpak at {}: {:?}",
                    path.display(),
                    err
                );
            }
        }
    }
    FactionPbrSet::fallback()
}

/// Load `assets/packs/faction_pbr.vpak` (`FPBR v1`) from disk with SHA-256 & KTX2
/// validation and optional software BC expansion; falls back cleanly to
/// `FactionPbrSet::fallback()` if absent or corrupt.
pub fn load_faction_pbr(hardware_bc: bool) -> FactionPbrSet {
    let mut set = load_faction_pbr_compressed();
    set.expand_if_needed(hardware_bc);
    set
}

// ---------------------------------------------------------------------------
// HFX1 v1 — Hero FX Pack (4-quadrant Cut Atlas + Holographic Hex Shield Maps)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HfxError {
    TooShort,
    BadMagic,
    BadVersion(u32),
    BadCutSide(u32),
    BadShieldSide(u32),
    BadFlags(u32),
    BadReserved,
    BadSectionBounds(usize),
    BadSha256,
    InvalidKtx2(&'static str),
}

/// Decoded Hero FX textures (`cut_*` 4-quadrant breach atlas + `shield_*` translucent
/// hex lattice maps) loaded from `assets/packs/hero_fx_pbr.vpak` (`HFX1 v1`), or
/// generated deterministically via `HeroFxSet::fallback()`.
pub struct HeroFxSet {
    pub cut_side: u32,
    pub shield_side: u32,
    pub cut_albedo: Image,
    pub cut_normal: Image,
    pub cut_orm: Image,
    pub cut_rim: Image,
    pub shield_albedo: Image,
    pub shield_emissive: Image,
    pub loaded: bool,
}

fn procedural_hex_shield_images() -> (Image, Image) {
    const SIDE: usize = 128;
    const COLS: f32 = 7.0;
    const ROWS: f32 = 4.0;
    const SQRT3: f32 = 1.732_050_8;
    // Periodic staggered hex lattice centers in a 1x1 unit brick containing two rows.
    const CENTERS: [(f32, f32); 11] = [
        (0.5, 0.25),
        (-0.5, 0.25),
        (1.5, 0.25),
        (0.5, 1.25),
        (0.5, -0.75),
        (0.0, 0.75),
        (1.0, 0.75),
        (0.0, -0.25),
        (1.0, -0.25),
        (0.0, 1.75),
        (1.0, 1.75),
    ];

    let mut albedo = QoiImage {
        width: SIDE as u32,
        height: SIDE as u32,
        rgba: Vec::with_capacity(SIDE * SIDE * 4),
    };
    let mut emissive = QoiImage {
        width: SIDE as u32,
        height: SIDE as u32,
        rgba: Vec::with_capacity(SIDE * SIDE * 4),
    };

    for y in 0..SIDE {
        let fy = ((y as f32 + 0.5) / SIDE as f32 * ROWS).fract();
        for x in 0..SIDE {
            let fx = ((x as f32 + 0.5) / SIDE as f32 * COLS).fract();
            let mut d1 = f32::INFINITY;
            let mut d2 = f32::INFINITY;
            for &(cx, cy) in &CENTERS {
                let dx = fx - cx;
                let dy = (fy - cy) * SQRT3;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist < d1 {
                    d2 = d1;
                    d1 = dist;
                } else if dist < d2 {
                    d2 = dist;
                }
            }
            let edge = (d2 - d1) * 0.5;
            // Crisp hexagonal strut line + soft plasma halo + translucent membrane interior.
            let line = (1.0 - ((edge - 0.025) / 0.042).clamp(0.0, 1.0)).powi(2);
            let halo = (1.0 - ((edge - 0.055) / 0.11).clamp(0.0, 1.0)).powi(2);
            let core = (1.0 - (d1 / 0.55).clamp(0.0, 1.0)) * 0.14;

            let ar = (70.0 + 135.0 * line + 45.0 * halo).clamp(0.0, 255.0) as u8;
            let ag = (210.0 + 45.0 * line + 25.0 * halo).clamp(0.0, 255.0) as u8;
            let ab = (240.0 + 15.0 * line).clamp(0.0, 255.0) as u8;
            let aa = (54.0 + 188.0 * line + 62.0 * halo + 22.0 * core).clamp(0.0, 255.0) as u8;
            albedo.rgba.extend_from_slice(&[ar, ag, ab, aa]);

            let er = (12.0 + 115.0 * line + 30.0 * halo).clamp(0.0, 255.0) as u8;
            let eg = (26.0 + 210.0 * line + 85.0 * halo + 24.0 * core).clamp(0.0, 255.0) as u8;
            let eb = (40.0 + 215.0 * line + 105.0 * halo + 32.0 * core).clamp(0.0, 255.0) as u8;
            emissive.rgba.extend_from_slice(&[er, eg, eb, 255]);
        }
    }

    (
        crate::tex::tile_image(qoi::build_tile(albedo, MipMode::SrgbColor), true),
        crate::tex::tile_image(qoi::build_tile(emissive, MipMode::SrgbColor), true),
    )
}

impl HeroFxSet {
    /// Parse, SHA-256 verify, and decode an `HFX1 v1` `.vpak` buffer.
    pub fn parse(bytes: &[u8]) -> Result<Self, HfxError> {
        let min_len = HFX1_HEADER_BYTES + HFX1_DIR_BYTES + TRAILER_BYTES;
        if bytes.len() < min_len {
            return Err(HfxError::TooShort);
        }
        if &bytes[0..4] != HFX1_MAGIC {
            return Err(HfxError::BadMagic);
        }
        let version = read_u32(bytes, 4);
        if version != HFX1_VERSION {
            return Err(HfxError::BadVersion(version));
        }
        let cut_side = read_u32(bytes, 8);
        if !cut_side.is_power_of_two() || !(16..=4096).contains(&cut_side) {
            return Err(HfxError::BadCutSide(cut_side));
        }
        let shield_side = read_u32(bytes, 12);
        if !shield_side.is_power_of_two() || !(16..=4096).contains(&shield_side) {
            return Err(HfxError::BadShieldSide(shield_side));
        }
        let flags = read_u32(bytes, 16);
        if flags != 0 {
            return Err(HfxError::BadFlags(flags));
        }
        if read_u32(bytes, 20) != 0 || bytes[24..32].iter().any(|&b| b != 0) {
            return Err(HfxError::BadReserved);
        }

        let dir_end = HFX1_HEADER_BYTES + HFX1_DIR_BYTES;
        let payload_end = bytes.len() - TRAILER_BYTES;
        let mut sections = [(0usize, 0usize); HFX1_SECTION_COUNT];
        for (i, slot) in sections.iter_mut().enumerate() {
            let base = HFX1_HEADER_BYTES + i * 8;
            let off = read_u32(bytes, base) as usize;
            let len = read_u32(bytes, base + 4) as usize;
            let end = off.checked_add(len).ok_or(HfxError::BadSectionBounds(i))?;
            if off < dir_end || len == 0 || end > payload_end {
                return Err(HfxError::BadSectionBounds(i));
            }
            *slot = (off, end);
        }

        if sha256(&bytes[..payload_end]) != bytes[payload_end..] {
            return Err(HfxError::BadSha256);
        }

        let cut_albedo = bc::decode_2d(
            &bytes[sections[0].0..sections[0].1],
            146,
            cut_side,
            true,
            true,
        )
        .ok_or(HfxError::InvalidKtx2("cut_albedo decode"))?;
        let cut_normal = bc::decode_2d(
            &bytes[sections[1].0..sections[1].1],
            141,
            cut_side,
            false,
            false,
        )
        .ok_or(HfxError::InvalidKtx2("cut_normal decode"))?;
        let cut_orm = bc::decode_2d(
            &bytes[sections[2].0..sections[2].1],
            145,
            cut_side,
            false,
            true,
        )
        .ok_or(HfxError::InvalidKtx2("cut_orm decode"))?;
        let cut_rim = bc::decode_2d(
            &bytes[sections[3].0..sections[3].1],
            146,
            cut_side,
            true,
            true,
        )
        .ok_or(HfxError::InvalidKtx2("cut_rim decode"))?;
        let shield_albedo = bc::decode_2d(
            &bytes[sections[4].0..sections[4].1],
            146,
            shield_side,
            true,
            true,
        )
        .ok_or(HfxError::InvalidKtx2("shield_albedo decode"))?;
        let shield_emissive = bc::decode_2d(
            &bytes[sections[5].0..sections[5].1],
            146,
            shield_side,
            true,
            true,
        )
        .ok_or(HfxError::InvalidKtx2("shield_emissive decode"))?;

        Ok(Self {
            cut_side,
            shield_side,
            cut_albedo,
            cut_normal,
            cut_orm,
            cut_rim,
            shield_albedo,
            shield_emissive,
            loaded: true,
        })
    }

    /// Expand BC5/BC7 textures to RGBA8 when the GPU lacks `TEXTURE_COMPRESSION_BC`,
    /// automatically capping to mip 1 (`0.5x` per side = `-75%` VRAM, `N09`).
    pub fn expand_if_needed(&mut self, hardware_bc: bool) {
        if !hardware_bc {
            expand_bc_software_capped(&mut self.cut_albedo);
            expand_bc_software_capped(&mut self.cut_normal);
            expand_bc_software_capped(&mut self.cut_orm);
            expand_bc_software_capped(&mut self.cut_rim);
            expand_bc_software_capped(&mut self.shield_albedo);
            expand_bc_software_capped(&mut self.shield_emissive);
            self.cut_side = self.cut_albedo.width();
            self.shield_side = self.shield_albedo.width();
        }
    }

    /// Deterministic procedural fallback reusing `pbr_cut::tiles()` and a clean
    /// 128x128 seamless cyan hexagonal lattice RGBA + emissive pair.
    pub fn fallback() -> Self {
        let (a, n, o, rim) = pbr_cut::tiles();
        let (shield_albedo, shield_emissive) = procedural_hex_shield_images();
        Self {
            cut_side: pbr_cut::SIDE as u32,
            shield_side: 128,
            cut_albedo: crate::tex::tile_image(a, true),
            cut_normal: crate::tex::tile_image(n, false),
            cut_orm: crate::tex::tile_image(o, false),
            cut_rim: crate::tex::tile_image(rim, true),
            shield_albedo,
            shield_emissive,
            loaded: false,
        }
    }
}

/// Load `assets/packs/hero_fx_pbr.vpak` (`HFX1 v1`) from disk without BC expansion
/// (useful on background loader threads before `hardware_bc` is queried); falls
/// back cleanly to `HeroFxSet::fallback()` if absent or corrupt.
pub fn load_hero_fx_compressed() -> HeroFxSet {
    for path in pack_candidate_paths(ENV_HERO_FX_VPAK, "hero_fx_pbr.vpak") {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        match HeroFxSet::parse(&bytes) {
            Ok(set) => {
                bevy::log::info!(
                    "Loaded hero_fx_pbr.vpak from {} (cut {}x{}, shield {}x{})",
                    path.display(),
                    set.cut_side,
                    set.cut_side,
                    set.shield_side,
                    set.shield_side,
                );
                return set;
            }
            Err(err) => {
                bevy::log::error!(
                    "Rejecting corrupt/invalid hero_fx_pbr.vpak at {}: {:?}",
                    path.display(),
                    err
                );
            }
        }
    }
    HeroFxSet::fallback()
}

/// Load `assets/packs/hero_fx_pbr.vpak` (`HFX1 v1`) from disk with SHA-256 & KTX2
/// validation and optional software BC expansion; falls back cleanly to
/// `HeroFxSet::fallback()` if absent or corrupt.
pub fn load_hero_fx(hardware_bc: bool) -> HeroFxSet {
    let mut set = load_hero_fx_compressed();
    set.expand_if_needed(hardware_bc);
    set
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn build_flpk(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(FLPK_MAGIC);
        out.extend_from_slice(&FLPK_VERSION.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        assert_eq!(out.len(), FLPK_HEADER_BYTES);

        let dir_end = (FLPK_HEADER_BYTES + entries.len() * FLPK_ENTRY_BYTES) as u64;
        let mut offset = dir_end;
        for &(key, payload) in entries {
            let mut key_buf = [0u8; 32];
            key_buf[..key.len()].copy_from_slice(key.as_bytes());
            out.extend_from_slice(&key_buf);
            out.extend_from_slice(&offset.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
            out.extend_from_slice(&sha256(payload));
            offset += payload.len() as u64;
        }
        for &(_, payload) in entries {
            out.extend_from_slice(payload);
        }
        let trailer = sha256(&out);
        out.extend_from_slice(&trailer);
        out
    }

    fn zstd_raw_frame(raw: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(raw.len() + 32);
        out.extend_from_slice(b"\x28\xb5\x2f\xfd");
        out.push(0x80 | 0x20);
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        let mut pos = 0;
        while pos < raw.len() {
            let chunk = (raw.len() - pos).min(128 * 1024);
            let last = u32::from(pos + chunk == raw.len());
            let hdr = ((chunk as u32) << 3) | last;
            out.push((hdr & 0xff) as u8);
            out.push(((hdr >> 8) & 0xff) as u8);
            out.push(((hdr >> 16) & 0xff) as u8);
            out.extend_from_slice(&raw[pos..pos + chunk]);
            pos += chunk;
        }
        out
    }

    fn synth_ktx2(vk: u32, side: u32, header_layers: u32, block: [u8; 16]) -> Vec<u8> {
        let layers = header_layers.max(1);
        let count = side.ilog2() + 1;
        let dfd_off = 80 + 24 * count;
        let dfd_len = if vk == 141 { 60u32 } else { 44u32 };
        let mut dfd = [0u8; 60];
        dfd[0] = dfd_len as u8;
        dfd[8] = 2;
        dfd[10] = dfd_len as u8 - 4;
        dfd[12..17].copy_from_slice(&[
            if vk == 141 { 132 } else { 134 },
            1,
            if vk == 146 { 2 } else { 1 },
            0,
            3,
        ]);
        dfd[17] = 3;
        dfd[20] = 16;
        dfd[30] = if vk == 141 { 63 } else { 127 };
        dfd[40..44].fill(255);
        if vk == 141 {
            dfd[44..48].copy_from_slice(&[64, 0, 63, 1]);
            dfd[56..].fill(255);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"\xabKTX 20\xbb\r\n\x1a\n");
        let hdr = [
            vk,
            1,
            side,
            side,
            0,
            header_layers,
            1,
            count,
            2,
            dfd_off,
            dfd_len,
            0,
            0,
            0,
            0,
            0,
            0,
        ];
        for w in hdr {
            out.extend_from_slice(&w.to_le_bytes());
        }
        let mut frames = Vec::with_capacity(count as usize);
        for level in (0..count as usize).rev() {
            let s = (side as usize >> level).max(4);
            let nblocks = layers as usize * (s / 4) * (s / 4);
            let mut raw = Vec::with_capacity(nblocks * 16);
            for _ in 0..nblocks {
                raw.extend_from_slice(&block);
            }
            frames.push((level, zstd_raw_frame(&raw), raw.len()));
        }
        let mut offset = (dfd_off + dfd_len) as u64;
        let mut index = vec![[0u64; 3]; count as usize];
        for (level, frame, raw_len) in &frames {
            index[*level] = [offset, frame.len() as u64, *raw_len as u64];
            offset += frame.len() as u64;
        }
        for entry in index {
            for field in entry {
                out.extend_from_slice(&field.to_le_bytes());
            }
        }
        out.extend_from_slice(&dfd[..dfd_len as usize]);
        for (_, frame, _) in frames {
            out.extend_from_slice(&frame);
        }
        out
    }

    fn build_fpbr(side: u32, grime_side: u32, grime_header_layers: u32) -> Vec<u8> {
        let mut mode6 = [0u8; 16];
        mode6[0] = 0x40;
        let mut bc5 = [128u8; 16];
        bc5[2..8].fill(0);
        bc5[10..16].fill(0);

        let secs = [
            synth_ktx2(146, side, FPBR_LAYERS, mode6),
            synth_ktx2(141, side, FPBR_LAYERS, bc5),
            synth_ktx2(145, side, FPBR_LAYERS, mode6),
            synth_ktx2(145, grime_side, grime_header_layers, mode6),
        ];

        let mut out = Vec::new();
        out.extend_from_slice(FPBR_MAGIC);
        out.extend_from_slice(&FPBR_VERSION.to_le_bytes());
        out.extend_from_slice(&FPBR_LAYERS.to_le_bytes());
        out.extend_from_slice(&side.to_le_bytes());
        out.extend_from_slice(&grime_side.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 8]);
        assert_eq!(out.len(), FPBR_HEADER_BYTES);

        let mut off = (FPBR_HEADER_BYTES + FPBR_DIR_BYTES) as u32;
        for sec in &secs {
            out.extend_from_slice(&off.to_le_bytes());
            out.extend_from_slice(&(sec.len() as u32).to_le_bytes());
            off += sec.len() as u32;
        }
        assert_eq!(out.len(), FPBR_HEADER_BYTES + FPBR_DIR_BYTES);
        for sec in &secs {
            out.extend_from_slice(sec);
        }
        let digest = sha256(&out);
        out.extend_from_slice(&digest);
        out
    }

    #[test]
    fn incremental_sha256_matches_slice_sha256() {
        for len in [0usize, 1, 3, 55, 56, 63, 64, 65, 127, 128, 129, 4097] {
            let data: Vec<u8> = (0..len).map(|i| ((i * 31 + 7) & 0xff) as u8).collect();
            let mut h = Sha256::new();
            for chunk in data.chunks(17) {
                h.update(chunk);
            }
            assert_eq!(h.finalize(), sha256(&data), "mismatch for len={len}");
        }
    }

    #[test]
    fn flpk_v1_roundtrip_open_and_corruption_rejection() {
        let blob = build_flpk(&[
            ("Tank", b"VXM1_TANK_PAYLOAD"),
            ("SkobaDrone/compact", b"VXM1_SKOBA_COMPACT_DATA_123456"),
        ]);

        // Slice roundtrip.
        let parsed = parse_flpk_slice(&blob).expect("valid FLPK v1");
        assert_eq!(parsed.get("Tank").copied(), Some(b"VXM1_TANK_PAYLOAD".as_slice()));
        assert_eq!(
            parsed.get("SkobaDrone/compact").copied(),
            Some(b"VXM1_SKOBA_COMPACT_DATA_123456".as_slice())
        );

        // Disk verified open + per-entry read roundtrip.
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_path = std::env::temp_dir().join(format!("rts_vox_test_flpk_{nonce}.vpak"));
        std::fs::write(&tmp_path, &blob).unwrap();
        let pack = FleetPack::open_verified(&tmp_path).expect("open_verified valid FLPK");
        assert_eq!(pack.len(), 2);
        assert!(pack.contains("Tank"));
        assert!(!pack.contains("Missing"));
        assert_eq!(
            pack.read_entry("Tank").unwrap().as_deref(),
            Some(b"VXM1_TANK_PAYLOAD".as_slice())
        );
        assert_eq!(pack.read_entry("Missing").unwrap(), None);

        // Tamper payload after open -> per-entry SHA-256 must fail!
        let mut tampered = blob.clone();
        let last_payload_idx = tampered.len() - TRAILER_BYTES - 1;
        tampered[last_payload_idx] ^= 0xFF;
        std::fs::write(&tmp_path, &tampered).unwrap();
        assert_eq!(
            pack.read_entry("SkobaDrone/compact").err(),
            Some(FlpkError::BadEntrySha256("SkobaDrone/compact".into()))
        );
        // Re-opening tampered file with open_verified must fail trailer SHA-256!
        assert_eq!(
            FleetPack::open_verified(&tmp_path).err(),
            Some(FlpkError::BadTrailerSha256)
        );
        let _ = std::fs::remove_file(&tmp_path);

        // Corrupt magic, version, flags, reserved, truncation, entry digest, duplicate key.
        let mut bad_magic = blob.clone();
        bad_magic[0] = b'X';
        assert_eq!(parse_flpk_slice(&bad_magic).err(), Some(FlpkError::BadMagic));

        let mut bad_ver = blob.clone();
        bad_ver[4] = 2;
        assert_eq!(parse_flpk_slice(&bad_ver).err(), Some(FlpkError::BadVersion(2)));

        let mut bad_flags = blob.clone();
        bad_flags[12] = 1;
        assert_eq!(parse_flpk_slice(&bad_flags).err(), Some(FlpkError::BadFlags(1)));

        let mut bad_res = blob.clone();
        bad_res[20] = 1;
        assert_eq!(parse_flpk_slice(&bad_res).err(), Some(FlpkError::BadReserved));

        assert_eq!(
            parse_flpk_slice(&blob[..blob.len() - 1]).err(),
            Some(FlpkError::InvalidBounds)
        );
        assert_eq!(parse_flpk_slice(&blob[..16]).err(), Some(FlpkError::TooShort));

        // Corrupt entry digest (with recomputed valid trailer) -> per-entry SHA-256 rejection.
        let mut bad_entry_sha = blob.clone();
        bad_entry_sha[FLPK_HEADER_BYTES + 48] ^= 0x01;
        let pay_end = bad_entry_sha.len() - TRAILER_BYTES;
        let new_trailer = sha256(&bad_entry_sha[..pay_end]);
        bad_entry_sha[pay_end..].copy_from_slice(&new_trailer);
        assert_eq!(
            parse_flpk_slice(&bad_entry_sha).err(),
            Some(FlpkError::BadEntrySha256("Tank".into()))
        );

        let dup = build_flpk(&[("Tank", b"aaa"), ("Tank", b"bbb")]);
        assert_eq!(
            parse_flpk_slice(&dup).err(),
            Some(FlpkError::DuplicateKey("Tank".into()))
        );

        // Missing key returns None cleanly.
        assert!(load_fleet_vxm("NonExistentUnit_XYZ_999").is_none());
        assert!(load_fleet_vxm("../escape").is_none());
    }

    #[test]
    fn flpk_v1_open_fast_rejects_bad_headers_and_corrupted_entry_payloads() {
        let blob = build_flpk(&[
            ("Tank", b"VXM2_TANK_FAST_OPEN_PAYLOAD"),
            ("AegisVortexT1", b"VXM2_AEGIS_FAST_OPEN_PAYLOAD_999"),
        ]);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_path = std::env::temp_dir().join(format!("rts_vox_test_flpk_fast_{nonce}.vpak"));

        // Valid fast open (and default FleetPack::open alias) reads entries cleanly.
        std::fs::write(&tmp_path, &blob).unwrap();
        let fast = FleetPack::open_fast(&tmp_path).expect("open_fast valid FLPK");
        assert_eq!(fast.len(), 2);
        assert_eq!(
            fast.read_entry("Tank").unwrap().as_deref(),
            Some(b"VXM2_TANK_FAST_OPEN_PAYLOAD".as_slice())
        );
        assert_eq!(
            FleetPack::open(&tmp_path)
                .expect("default open uses fast path")
                .read_entry("AegisVortexT1")
                .unwrap()
                .as_deref(),
            Some(b"VXM2_AEGIS_FAST_OPEN_PAYLOAD_999".as_slice())
        );

        // Bad magic must fail immediately on fast open.
        let mut bad_magic = blob.clone();
        bad_magic[0] = b'Z';
        std::fs::write(&tmp_path, &bad_magic).unwrap();
        assert_eq!(FleetPack::open_fast(&tmp_path).err(), Some(FlpkError::BadMagic));

        // Truncated header and truncated payload/table bounds must fail on fast open.
        std::fs::write(&tmp_path, &blob[..16]).unwrap();
        assert_eq!(FleetPack::open_fast(&tmp_path).err(), Some(FlpkError::TooShort));
        std::fs::write(&tmp_path, &blob[..blob.len() - 1]).unwrap();
        assert_eq!(
            FleetPack::open_fast(&tmp_path).err(),
            Some(FlpkError::InvalidBounds)
        );

        // Corrupted payload byte: fast open skips full-file trailer scan, but
        // reading the tampered entry MUST still fail via per-entry SHA-256!
        let mut tampered = blob.clone();
        let last_payload_idx = tampered.len() - TRAILER_BYTES - 1;
        tampered[last_payload_idx] ^= 0x5A;
        std::fs::write(&tmp_path, &tampered).unwrap();
        let reopened = FleetPack::open_fast(&tmp_path)
            .expect("open_fast accepts intact header/directory without full-file trailer scan");
        assert_eq!(
            reopened.read_entry("Tank").unwrap().as_deref(),
            Some(b"VXM2_TANK_FAST_OPEN_PAYLOAD".as_slice())
        );
        assert_eq!(
            reopened.read_entry("AegisVortexT1").err(),
            Some(FlpkError::BadEntrySha256("AegisVortexT1".into()))
        );
        assert_eq!(
            FleetPack::open_verified(&tmp_path).err(),
            Some(FlpkError::BadTrailerSha256)
        );

        let _ = std::fs::remove_file(&tmp_path);
    }

    #[test]
    fn fpbr_v1_roundtrip_expansion_corruption_and_fallback() {
        for grime_layers in [0u32, 1u32] {
            let blob = build_fpbr(16, 16, grime_layers);
            let mut set = FactionPbrSet::parse(&blob).expect("valid FPBR v1");
            assert!(set.loaded);
            assert_eq!(set.side, 16);
            assert_eq!(set.grime_side, 16);
            assert_eq!(set.albedo.texture_descriptor.size.depth_or_array_layers, 10);
            assert_eq!(set.normal.texture_descriptor.size.depth_or_array_layers, 10);
            assert_eq!(set.orm.texture_descriptor.size.depth_or_array_layers, 10);
            assert_eq!(set.grime.texture_descriptor.size.depth_or_array_layers, 1);
            assert_eq!(set.albedo.texture_descriptor.format, TextureFormat::Bc7RgbaUnormSrgb);
            assert_eq!(set.normal.texture_descriptor.format, TextureFormat::Bc5RgUnorm);
            assert_eq!(set.orm.texture_descriptor.format, TextureFormat::Bc7RgbaUnorm);
            assert_eq!(set.grime.texture_descriptor.format, TextureFormat::Bc7RgbaUnorm);

            set.expand_if_needed(false);
            assert_eq!(set.albedo.texture_descriptor.format, TextureFormat::Rgba8UnormSrgb);
            assert_eq!(set.normal.texture_descriptor.format, TextureFormat::Rgba8Unorm);
            assert_eq!(set.orm.texture_descriptor.format, TextureFormat::Rgba8Unorm);
            assert_eq!(set.grime.texture_descriptor.format, TextureFormat::Rgba8Unorm);
            // Software BC automatically caps to mip 1 (16 -> 8, -75% VRAM).
            assert_eq!(set.side, 8);
            assert_eq!(set.grime_side, 8);
            assert_eq!(set.albedo.width(), 8);
            assert_eq!(set.albedo.texture_descriptor.mip_level_count, 4);
            assert_eq!(set.grime.width(), 8);
            assert_eq!(set.grime.texture_descriptor.mip_level_count, 4);
        }

        let blob = build_fpbr(16, 16, 0);
        let mut bad_magic = blob.clone();
        bad_magic[0] = b'X';
        assert_eq!(FactionPbrSet::parse(&bad_magic).err(), Some(FpbrError::BadMagic));

        let mut bad_layers = blob.clone();
        bad_layers[8] = 8;
        assert_eq!(FactionPbrSet::parse(&bad_layers).err(), Some(FpbrError::BadLayerCount(8)));

        let mut bad_sha = blob.clone();
        bad_sha[FPBR_HEADER_BYTES + FPBR_DIR_BYTES + 4] ^= 0x01;
        assert_eq!(FactionPbrSet::parse(&bad_sha).err(), Some(FpbrError::BadSha256));

        let mut bad_flags = blob.clone();
        bad_flags[20] = 1;
        assert_eq!(FactionPbrSet::parse(&bad_flags).err(), Some(FpbrError::BadFlags(1)));

        assert_eq!(FactionPbrSet::parse(&blob[..32]).err(), Some(FpbrError::TooShort));

        // Deterministic procedural fallback check.
        let fb = FactionPbrSet::fallback();
        assert!(!fb.loaded);
        assert_eq!(fb.side, 16);
        assert_eq!(fb.albedo.texture_descriptor.size.depth_or_array_layers, 10);
        assert_eq!(fb.albedo.texture_descriptor.mip_level_count, 5);
        assert_eq!(
            fb.albedo.texture_view_descriptor.as_ref().and_then(|d| d.dimension),
            Some(TextureViewDimension::D2Array)
        );
        assert_eq!(fb.grime.texture_descriptor.size.depth_or_array_layers, 1);
        assert!(fb.grime.texture_view_descriptor.is_none());
    }

    fn build_hfx1(cut_side: u32, shield_side: u32, header_layers: u32) -> Vec<u8> {
        // Mode 6 BC7 block with non-trivial translucent alpha (e0.a = 30, e1.a = 110).
        let mut mode6_rgba = [0u8; 16];
        let mut bits: u128 = 0x40;
        for (c, (e0, e1)) in [(20u128, 90u128), (80, 120), (100, 127), (30, 110)]
            .into_iter()
            .enumerate()
        {
            bits |= (e0 & 127) << (7 + 14 * c);
            bits |= (e1 & 127) << (14 + 14 * c);
        }
        bits |= 1u128 << 64; // p1 = 1
        bits |= 15u128 << 68; // pixel 1 uses endpoint 1
        mode6_rgba.copy_from_slice(&bits.to_le_bytes());

        let mut bc5 = [128u8; 16];
        bc5[2..8].fill(0);
        bc5[10..16].fill(0);

        let secs = [
            synth_ktx2(146, cut_side, header_layers, mode6_rgba),
            synth_ktx2(141, cut_side, header_layers, bc5),
            synth_ktx2(145, cut_side, header_layers, mode6_rgba),
            synth_ktx2(146, cut_side, header_layers, mode6_rgba),
            synth_ktx2(146, shield_side, header_layers, mode6_rgba),
            synth_ktx2(146, shield_side, header_layers, mode6_rgba),
        ];

        let mut out = Vec::new();
        out.extend_from_slice(HFX1_MAGIC);
        out.extend_from_slice(&HFX1_VERSION.to_le_bytes());
        out.extend_from_slice(&cut_side.to_le_bytes());
        out.extend_from_slice(&shield_side.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // flags
        out.extend_from_slice(&0u32.to_le_bytes()); // reserved_u32
        out.extend_from_slice(&[0u8; 8]); // reserved8
        assert_eq!(out.len(), HFX1_HEADER_BYTES);

        let mut off = (HFX1_HEADER_BYTES + HFX1_DIR_BYTES) as u32;
        for sec in &secs {
            out.extend_from_slice(&off.to_le_bytes());
            out.extend_from_slice(&(sec.len() as u32).to_le_bytes());
            off += sec.len() as u32;
        }
        assert_eq!(out.len(), HFX1_HEADER_BYTES + HFX1_DIR_BYTES);
        for sec in &secs {
            out.extend_from_slice(sec);
        }
        let digest = sha256(&out);
        out.extend_from_slice(&digest);
        out
    }

    #[test]
    fn hfx1_v1_roundtrip_expansion_corruption_and_fallback() {
        for header_layers in [0u32, 1u32] {
            let blob = build_hfx1(32, 16, header_layers);
            let mut set = HeroFxSet::parse(&blob).expect("valid HFX1 v1");
            assert!(set.loaded);
            assert_eq!(set.cut_side, 32);
            assert_eq!(set.shield_side, 16);
            assert_eq!(set.cut_albedo.texture_descriptor.format, TextureFormat::Bc7RgbaUnormSrgb);
            assert_eq!(set.cut_normal.texture_descriptor.format, TextureFormat::Bc5RgUnorm);
            assert_eq!(set.cut_orm.texture_descriptor.format, TextureFormat::Bc7RgbaUnorm);
            assert_eq!(set.cut_rim.texture_descriptor.format, TextureFormat::Bc7RgbaUnormSrgb);
            assert_eq!(set.shield_albedo.texture_descriptor.format, TextureFormat::Bc7RgbaUnormSrgb);
            assert_eq!(set.shield_emissive.texture_descriptor.format, TextureFormat::Bc7RgbaUnormSrgb);
            assert_eq!(set.cut_albedo.width(), 32);
            assert_eq!(set.shield_albedo.width(), 16);

            set.expand_if_needed(false);
            assert_eq!(set.cut_albedo.texture_descriptor.format, TextureFormat::Rgba8UnormSrgb);
            assert_eq!(set.cut_normal.texture_descriptor.format, TextureFormat::Rgba8Unorm);
            assert_eq!(set.cut_orm.texture_descriptor.format, TextureFormat::Rgba8Unorm);
            assert_eq!(set.cut_rim.texture_descriptor.format, TextureFormat::Rgba8UnormSrgb);
            assert_eq!(set.shield_albedo.texture_descriptor.format, TextureFormat::Rgba8UnormSrgb);
            assert_eq!(set.shield_emissive.texture_descriptor.format, TextureFormat::Rgba8UnormSrgb);
            // Software BC automatically caps to mip 1 (32 -> 16, 16 -> 8, -75% VRAM).
            assert_eq!(set.cut_side, 16);
            assert_eq!(set.shield_side, 8);
            assert_eq!(set.cut_albedo.width(), 16);
            assert_eq!(set.cut_albedo.texture_descriptor.mip_level_count, 5);
            assert_eq!(set.shield_albedo.width(), 8);
            assert_eq!(set.shield_albedo.texture_descriptor.mip_level_count, 4);
            // Verify translucent alpha survived BC7 Mode-6 RGBA decode + mip-1 capped expand.
            let shield_px = set.shield_albedo.data.as_deref().unwrap();
            assert_eq!(shield_px[3], 60);
            assert_eq!(shield_px[7], 221);
        }

        let blob = build_hfx1(32, 16, 0);
        assert_eq!(HeroFxSet::parse(&blob[..32]).err(), Some(HfxError::TooShort));

        let mut bad_magic = blob.clone();
        bad_magic[0] = b'X';
        assert_eq!(HeroFxSet::parse(&bad_magic).err(), Some(HfxError::BadMagic));

        let mut bad_ver = blob.clone();
        bad_ver[4] = 2;
        assert_eq!(HeroFxSet::parse(&bad_ver).err(), Some(HfxError::BadVersion(2)));

        let mut bad_cut_side = blob.clone();
        bad_cut_side[8..12].copy_from_slice(&24u32.to_le_bytes());
        assert_eq!(HeroFxSet::parse(&bad_cut_side).err(), Some(HfxError::BadCutSide(24)));

        let mut bad_shield_side = blob.clone();
        bad_shield_side[12..16].copy_from_slice(&8u32.to_le_bytes());
        assert_eq!(HeroFxSet::parse(&bad_shield_side).err(), Some(HfxError::BadShieldSide(8)));

        let mut bad_flags = blob.clone();
        bad_flags[16] = 1;
        assert_eq!(HeroFxSet::parse(&bad_flags).err(), Some(HfxError::BadFlags(1)));

        let mut bad_res = blob.clone();
        bad_res[20] = 1;
        assert_eq!(HeroFxSet::parse(&bad_res).err(), Some(HfxError::BadReserved));

        let mut bad_res8 = blob.clone();
        bad_res8[31] = 1;
        assert_eq!(HeroFxSet::parse(&bad_res8).err(), Some(HfxError::BadReserved));

        let mut bad_sha = blob.clone();
        bad_sha[HFX1_HEADER_BYTES + HFX1_DIR_BYTES + 4] ^= 0x01;
        assert_eq!(HeroFxSet::parse(&bad_sha).err(), Some(HfxError::BadSha256));

        // Truncated payload rejects cleanly with bounds error (never panics).
        assert_eq!(
            HeroFxSet::parse(&blob[..blob.len() - 1]).err(),
            Some(HfxError::BadSectionBounds(5))
        );

        // Deterministic procedural fallback check: 512^2 cut + 128^2 hex lattice RGBA/emissive.
        let fb = HeroFxSet::fallback();
        let fb2 = HeroFxSet::fallback();
        assert!(!fb.loaded);
        assert_eq!(fb.cut_side, pbr_cut::SIDE as u32);
        assert_eq!(fb.shield_side, 128);
        assert_eq!(fb.cut_albedo.width(), pbr_cut::SIDE as u32);
        assert_eq!(fb.shield_albedo.width(), 128);
        assert_eq!(fb.shield_albedo.texture_descriptor.mip_level_count, 8);
        assert_eq!(fb.shield_albedo.data, fb2.shield_albedo.data);
        assert_eq!(fb.shield_emissive.data, fb2.shield_emissive.data);
        let sa = fb.shield_albedo.data.as_deref().unwrap();
        let level0 = &sa[..128 * 128 * 4];
        let min_a = level0.chunks_exact(4).map(|p| p[3]).min().unwrap();
        let max_a = level0.chunks_exact(4).map(|p| p[3]).max().unwrap();
        assert!(min_a < 90 && max_a > 200, "hex lattice alpha contrast: {min_a}..{max_a}");
        let se = fb.shield_emissive.data.as_deref().unwrap();
        let max_emissive_b = se[..128 * 128 * 4].chunks_exact(4).map(|p| p[2]).max().unwrap();
        assert!(max_emissive_b > 220, "hex lattice cyan emissive peak: {max_emissive_b}");
    }
}
