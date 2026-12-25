//! Wave A1: Living blast-reactive foliage `ExtendedMaterial<StandardMaterial, FoliageExt>`,
//! compact `<= 64 KiB` Main-World `FoliageStampBuffer`, Castaño (2010) coverage-preserving
//! alpha mipmaps, and biome-matched chlorophyll SSS + rock palettes for all 9 battle maps.

use super::super::{world_bindings, world_quality, GasCamera, GasInput, Scene};
use bevy::{
    asset::{RenderAssetUsages, uuid_handle},
    pbr::{ExtendedMaterial, MaterialExtension, MaterialPlugin},
    prelude::*,
    render::{
        render_resource::{AsBindGroup, ShaderType},
        storage::ShaderBuffer,
    },
    shader::{ShaderRef, ValidateShader},
};
use modding::range::RangeLayout;
use render::gas::ground_detail::{GroundDetail, GroundStamp, StampKind};

pub const FOLIAGE_SHADER: Handle<Shader> = uuid_handle!("9f47b82c-51d6-4e1a-8c3e-6b2a7d91f405");

/// Near-ring radial alpha fade bounds for `grass.rs` (`42..48 m` in world dm = `420..480`).
pub const GRASS_FADE_INNER_DM: f32 = 420.0;
pub const GRASS_FADE_OUTER_DM: f32 = 480.0;

/// Compact spatial `FoliageStampBuffer` layout (`49,168 B = 48.0 KiB <= 64 KiB`).
pub const STAMP_GRID_SIDE: usize = 32;
pub const STAMP_GRID_CELLS: usize = STAMP_GRID_SIDE * STAMP_GRID_SIDE;
pub const STAMP_GRID_VEC4S: usize = STAMP_GRID_CELLS / 2;
pub const STAMP_MAX_CELL_REFS: usize = 8;
pub const STAMP_MAX_REFS: usize = 2048;
pub const STAMP_REFS_VEC4S: usize = STAMP_MAX_REFS / 4;
pub const STAMP_MAX_COUNT: usize = 1024;
pub const STAMP_DATA_VEC4S: usize = STAMP_MAX_COUNT * 2;
pub const STAMP_GRID_BASE: usize = 1;
pub const STAMP_REFS_BASE: usize = STAMP_GRID_BASE + STAMP_GRID_VEC4S;
pub const STAMP_DATA_BASE: usize = STAMP_REFS_BASE + STAMP_REFS_VEC4S;
pub const STAMP_BUFFER_VEC4S: usize = STAMP_DATA_BASE + STAMP_DATA_VEC4S;
pub const STAMP_BUFFER_BYTES: usize = STAMP_BUFFER_VEC4S * 16;

const _: () = assert!(STAMP_BUFFER_BYTES <= 64 * 1024);

pub type FoliageMaterial = ExtendedMaterial<StandardMaterial, FoliageExt>;

/// Biome geological & botanical classification shared across `FoliageExt` and `range_landscape`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BiomeKind {
    ProvingGround,
    VolcanicBasalt,
    VolcanicCaldera,
    AlpineGranite,
    QuarryIronstone,
    TemperateLimestone,
}

impl BiomeKind {
    /// Linear chlorophyll subsurface-scattering tint (all channels clamped `<= 1.0`).
    pub(crate) const fn sss_tint(self) -> [f32; 3] {
        match self {
            Self::ProvingGround => [0.74, 0.92, 0.34],
            Self::VolcanicBasalt => [0.64, 0.78, 0.30],
            Self::VolcanicCaldera => [0.76, 0.78, 0.28],
            Self::AlpineGranite => [0.62, 0.90, 0.42],
            Self::QuarryIronstone => [0.80, 0.86, 0.30],
            Self::TemperateLimestone => [0.68, 0.94, 0.36],
        }
    }

    /// Ambient breeze strength multiplier for this biome.
    pub(crate) const fn wind_speed(self) -> f32 {
        match self {
            Self::AlpineGranite => 1.28,
            Self::QuarryIronstone => 1.08,
            Self::ProvingGround | Self::TemperateLimestone => 1.0,
            Self::VolcanicBasalt | Self::VolcanicCaldera => 0.88,
        }
    }

    /// Six geological rock-tone sRGB tints matching each map's bedrock & soil palette.
    /// `ProvingGround` preserves the exact original authored sandstone tones.
    pub(crate) const fn rock_palette_srgb(self) -> [[f32; 3]; 6] {
        match self {
            Self::ProvingGround => [
                [0.91, 0.68, 0.54],
                [0.82, 0.59, 0.48],
                [0.88, 0.77, 0.65],
                [0.81, 0.71, 0.62],
                [0.76, 0.69, 0.61],
                [0.57, 0.52, 0.43],
            ],
            Self::VolcanicBasalt => [
                [0.34, 0.35, 0.39],
                [0.27, 0.28, 0.32],
                [0.42, 0.41, 0.41],
                [0.32, 0.33, 0.36],
                [0.25, 0.26, 0.29],
                [0.20, 0.21, 0.24],
            ],
            Self::VolcanicCaldera => [
                [0.44, 0.39, 0.36],
                [0.34, 0.31, 0.29],
                [0.48, 0.44, 0.40],
                [0.37, 0.35, 0.33],
                [0.29, 0.28, 0.27],
                [0.23, 0.22, 0.21],
            ],
            Self::AlpineGranite => [
                [0.72, 0.75, 0.79],
                [0.62, 0.66, 0.71],
                [0.78, 0.79, 0.80],
                [0.58, 0.61, 0.66],
                [0.51, 0.54, 0.59],
                [0.41, 0.44, 0.49],
            ],
            Self::QuarryIronstone => [
                [0.81, 0.66, 0.50],
                [0.71, 0.55, 0.42],
                [0.74, 0.68, 0.60],
                [0.64, 0.60, 0.54],
                [0.57, 0.54, 0.49],
                [0.45, 0.41, 0.37],
            ],
            Self::TemperateLimestone => [
                [0.75, 0.73, 0.68],
                [0.65, 0.64, 0.60],
                [0.79, 0.77, 0.72],
                [0.62, 0.62, 0.58],
                [0.55, 0.56, 0.53],
                [0.44, 0.44, 0.40],
            ],
        }
    }
}

/// Classify a map layout into its geological & botanical biome without relying on filenames.
pub(crate) fn classify_biome(layout: Option<&RangeLayout>) -> BiomeKind {
    let Some(map) = layout else {
        return BiomeKind::TemperateLimestone;
    };
    if world_bindings::proving_ground(map) {
        return BiomeKind::ProvingGround;
    }
    if map
        .zones
        .iter()
        .any(|z| z.name.contains("Кальдер") || z.name.contains("Базальтовый карьер"))
    {
        return BiomeKind::VolcanicCaldera;
    }
    if (map.ground_level <= 96 && map.forest_regions.is_some())
        || map
            .zones
            .iter()
            .any(|z| z.name.contains("солончак") || z.name.contains("Базальт"))
    {
        return BiomeKind::VolcanicBasalt;
    }
    if map.size[1] >= 1200 {
        return BiomeKind::AlpineGranite;
    }
    if !map.canyons.is_empty() || !map.peaks.is_empty() {
        return BiomeKind::QuarryIronstone;
    }
    BiomeKind::TemperateLimestone
}

/// Foliage layer class configuring per-material sway stiffness, atlas row count, and ring fade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FoliageLayer {
    GrassMeadow,
    GrassBlades,
    Scrub,
    Woods,
}

impl FoliageLayer {
    const fn canopy_vec(self) -> Vec4 {
        match self {
            // (sway_amp, flutter_freq, atlas_rows, pivot_height_dm)
            Self::GrassMeadow => Vec4::new(1.0, 1.0, 2.0, 4.5),
            Self::GrassBlades => Vec4::new(1.0, 1.15, 1.0, 3.8),
            Self::Scrub => Vec4::new(0.62, 0.85, 2.0, 8.5),
            Self::Woods => Vec4::new(0.28, 0.55, 2.0, 42.0),
        }
    }

    const fn sss_strength(self) -> f32 {
        match self {
            Self::GrassMeadow | Self::GrassBlades => 0.28,
            Self::Scrub => 0.24,
            Self::Woods => 0.18,
        }
    }

    const fn uses_near_ring_fade(self) -> bool {
        matches!(self, Self::GrassMeadow | Self::GrassBlades)
    }
}

/// Uniform payload bound at `@group(#{MATERIAL_BIND_GROUP}) @binding(100)`.
#[derive(Clone, Copy, Debug, PartialEq, ShaderType, Reflect)]
pub struct FoliageEnv {
    /// `xy` = prevailing wind XZ dir, `z` = wind speed, `w` = simulation seconds.
    pub wind: Vec4,
    /// `rgb` = biome chlorophyll SSS tint (linear), `a` = SSS gain (`<= 0.35`).
    pub sss_tint: Vec4,
    /// `xy` = near-ring center XZ (dm), `z` = fade inner radius (dm), `w` = fade outer radius (dm, `<= 0` off).
    pub ring_fade: Vec4,
    /// `x` = sway amp, `y` = flutter freq, `z` = atlas rows (`1.0` or `2.0`), `w` = pivot height (dm).
    pub canopy: Vec4,
    /// Mirrored `GasParams::pressure` (`w > 0`: expanding blast wave; `w < 0`: Hover downwash cushion).
    pub pressure: [Vec4; 8],
    /// Mirrored `GasParams::pressure_age` (8 ages in seconds across 2 `Vec4`s).
    pub pressure_age: [Vec4; 2],
}

impl Default for FoliageEnv {
    fn default() -> Self {
        Self::for_layer(
            FoliageLayer::GrassMeadow,
            BiomeKind::ProvingGround,
            0.0,
            [0.0, 0.0],
            [Vec4::ZERO; 8],
            [Vec4::ZERO; 2],
        )
    }
}

impl FoliageEnv {
    pub(crate) fn for_layer(
        layer: FoliageLayer,
        biome: BiomeKind,
        sim_time: f32,
        focus_xz: [f32; 2],
        pressure: [Vec4; 8],
        pressure_age: [Vec4; 2],
    ) -> Self {
        let tint = biome.sss_tint();
        let ring_fade = if layer.uses_near_ring_fade() {
            Vec4::new(focus_xz[0], focus_xz[1], GRASS_FADE_INNER_DM, GRASS_FADE_OUTER_DM)
        } else {
            Vec4::ZERO
        };
        Self {
            wind: Vec4::new(0.832, 0.555, biome.wind_speed(), sim_time),
            sss_tint: Vec4::new(tint[0], tint[1], tint[2], layer.sss_strength().min(0.35)),
            ring_fade,
            canopy: layer.canopy_vec(),
            pressure,
            pressure_age,
        }
    }
}

/// PBR `MaterialExtension` providing wind gusts, 65° shockwave + hover downwash bending,
/// track crush/splay, crater blast defoliation/scorch, bounded chlorophyll SSS, and
/// smooth 42..48 m near-ring alpha fade in both forward and prepass/shadow pipelines.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct FoliageExt {
    #[uniform(100)]
    pub env: FoliageEnv,
    #[storage(101, read_only)]
    pub stamps: Handle<ShaderBuffer>,
}

impl MaterialExtension for FoliageExt {
    fn vertex_shader() -> ShaderRef {
        FOLIAGE_SHADER.into()
    }

    fn fragment_shader() -> ShaderRef {
        FOLIAGE_SHADER.into()
    }

    fn prepass_vertex_shader() -> ShaderRef {
        FOLIAGE_SHADER.into()
    }

    fn prepass_fragment_shader() -> ShaderRef {
        FOLIAGE_SHADER.into()
    }
}

/// Write a `Vec4` in little-endian IEEE-754 bytes at `vec4_index` inside a `ShaderBuffer` byte slice.
#[inline]
fn write_vec4(bytes: &mut [u8], vec4_index: usize, v: Vec4) {
    let base = vec4_index * 16;
    if let Some(dst) = bytes.get_mut(base..base + 16) {
        dst[0..4].copy_from_slice(&v.x.to_le_bytes());
        dst[4..8].copy_from_slice(&v.y.to_le_bytes());
        dst[8..12].copy_from_slice(&v.z.to_le_bytes());
        dst[12..16].copy_from_slice(&v.w.to_le_bytes());
    }
}

#[cfg(test)]
#[inline]
fn read_vec4(bytes: &[u8], vec4_index: usize) -> Vec4 {
    let base = vec4_index * 16;
    let src = &bytes[base..base + 16];
    Vec4::new(
        f32::from_le_bytes(src[0..4].try_into().unwrap()),
        f32::from_le_bytes(src[4..8].try_into().unwrap()),
        f32::from_le_bytes(src[8..12].try_into().unwrap()),
        f32::from_le_bytes(src[12..16].try_into().unwrap()),
    )
}

/// Allocate an empty fixed-size `48 KiB` (`<= 64 KiB`) `FoliageStampBuffer`.
pub fn default_foliage_stamp_buffer() -> ShaderBuffer {
    ShaderBuffer::new(
        &vec![0u8; STAMP_BUFFER_BYTES],
        RenderAssetUsages::default(),
    )
}

#[inline]
fn stamp_reach(s: &GroundStamp) -> f32 {
    match s.kind {
        StampKind::Tread => (s.extent + 1.2).hypot(s.secondary * 1.35),
        StampKind::Hover => s.extent + 0.5,
        StampKind::Blast => s.extent * 1.35 + 1.0,
    }
}

#[inline]
fn encode_kind_strength(kind: StampKind, strength: f32) -> f32 {
    let s = strength.clamp(0.02, 0.96);
    match kind {
        StampKind::Tread => s,
        StampKind::Hover => 1.0 + s,
        StampKind::Blast => 2.0 + s,
    }
}

/// Pack active `GroundDetail` stamps into the fixed `48 KiB` (`<= 64 KiB`) spatial table.
/// Prioritizes `StampKind::Blast` craters ahead of `Hover`/`Tread` so heavy track traffic
/// can never evict crater scorch or defoliation from foliage cells.
pub fn pack_foliage_stamps_into(detail: &GroundDetail, out: &mut Vec<u8>) {
    out.resize(STAMP_BUFFER_BYTES, 0);
    out.fill(0);

    let raw = detail.stamps();
    if raw.is_empty() {
        return;
    }

    // Prioritize Blast craters first (newest-first), then Hover/Tread (newest-first).
    let mut selected: Vec<GroundStamp> = Vec::with_capacity(raw.len().min(STAMP_MAX_COUNT));
    let mut blasts: Vec<&GroundStamp> = raw
        .iter()
        .filter(|s| s.kind == StampKind::Blast && s.strength > 0.005)
        .collect();
    blasts.sort_by(|a, b| b.serial.cmp(&a.serial));
    for s in blasts.into_iter().take(STAMP_MAX_COUNT) {
        selected.push(*s);
    }

    if selected.len() < STAMP_MAX_COUNT {
        let mut others: Vec<&GroundStamp> = raw
            .iter()
            .filter(|s| s.kind != StampKind::Blast && s.strength > 0.005)
            .collect();
        others.sort_by(|a, b| b.serial.cmp(&a.serial));
        let rem = STAMP_MAX_COUNT - selected.len();
        for s in others.into_iter().take(rem) {
            selected.push(*s);
        }
    }

    if selected.is_empty() {
        return;
    }

    // Compute XZ bounding box enclosing all selected stamps + reach halos.
    let mut min_x = f32::INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    for s in &selected {
        let r = stamp_reach(s);
        min_x = min_x.min(s.pos.x - r);
        min_z = min_z.min(s.pos.z - r);
        max_x = max_x.max(s.pos.x + r);
        max_z = max_z.max(s.pos.z + r);
    }
    let span = (max_x - min_x).max(max_z - min_z).max(16.0);
    let cell_size = (span / STAMP_GRID_SIDE as f32).max(1.0);
    let inv_cell = 1.0 / cell_size;

    // Bin stamp indices into the 32x32 grid (Blast stamps already come first in `selected`).
    let mut cells: Vec<[u16; STAMP_MAX_CELL_REFS]> =
        vec![[0u16; STAMP_MAX_CELL_REFS]; STAMP_GRID_CELLS];
    let mut counts: Vec<u8> = vec![0u8; STAMP_GRID_CELLS];
    for (idx, s) in selected.iter().enumerate() {
        let r = stamp_reach(s);
        let x0 = (((s.pos.x - r) - min_x) * inv_cell).floor() as i32;
        let z0 = (((s.pos.z - r) - min_z) * inv_cell).floor() as i32;
        let x1 = (((s.pos.x + r) - min_x) * inv_cell).floor() as i32;
        let z1 = (((s.pos.z + r) - min_z) * inv_cell).floor() as i32;
        let cx0 = x0.clamp(0, STAMP_GRID_SIDE as i32 - 1) as usize;
        let cz0 = z0.clamp(0, STAMP_GRID_SIDE as i32 - 1) as usize;
        let cx1 = x1.clamp(0, STAMP_GRID_SIDE as i32 - 1) as usize;
        let cz1 = z1.clamp(0, STAMP_GRID_SIDE as i32 - 1) as usize;
        for cz in cz0..=cz1 {
            let row = cz * STAMP_GRID_SIDE;
            for cx in cx0..=cx1 {
                let ci = row + cx;
                let c = counts[ci] as usize;
                if c < STAMP_MAX_CELL_REFS {
                    cells[ci][c] = idx as u16;
                    counts[ci] = (c + 1) as u8;
                }
            }
        }
    }

    // Enforce global 2048-ref budget uniformly if dense battles saturate every cell.
    let total_refs: usize = counts.iter().map(|&c| usize::from(c)).sum();
    let per_cell_cap = if total_refs <= STAMP_MAX_REFS {
        STAMP_MAX_CELL_REFS
    } else {
        let mut cap = STAMP_MAX_CELL_REFS;
        while cap > 1 {
            let used: usize = counts.iter().map(|&c| usize::from(c).min(cap)).sum();
            if used <= STAMP_MAX_REFS {
                break;
            }
            cap -= 1;
        }
        cap
    };

    // Write header [0]: (origin_x, origin_z, inv_cell, active_stamps).
    write_vec4(
        out,
        0,
        Vec4::new(min_x, min_z, inv_cell, selected.len() as f32),
    );

    // Pack cell descriptors (2 cells per vec4) + flat ref list (4 indices per vec4).
    let mut ref_cursor = 0usize;
    let mut cell_meta = [(0.0f32, 0.0f32); STAMP_GRID_CELLS];
    let mut flat_refs = [0.0f32; STAMP_MAX_REFS];
    for ci in 0..STAMP_GRID_CELLS {
        let want = usize::from(counts[ci]).min(per_cell_cap);
        let take = want.min(STAMP_MAX_REFS.saturating_sub(ref_cursor));
        if take > 0 {
            cell_meta[ci] = (ref_cursor as f32, take as f32);
            for k in 0..take {
                flat_refs[ref_cursor + k] = f32::from(cells[ci][k]);
            }
            ref_cursor += take;
        }
    }

    for pair_idx in 0..STAMP_GRID_VEC4S {
        let (s0, c0) = cell_meta[pair_idx * 2];
        let (s1, c1) = cell_meta[pair_idx * 2 + 1];
        write_vec4(out, STAMP_GRID_BASE + pair_idx, Vec4::new(s0, c0, s1, c1));
    }

    for chunk_idx in 0..STAMP_REFS_VEC4S {
        let b = chunk_idx * 4;
        write_vec4(
            out,
            STAMP_REFS_BASE + chunk_idx,
            Vec4::new(
                flat_refs[b],
                flat_refs[b + 1],
                flat_refs[b + 2],
                flat_refs[b + 3],
            ),
        );
    }

    for (idx, s) in selected.iter().enumerate() {
        let base = STAMP_DATA_BASE + idx * 2;
        write_vec4(out, base, Vec4::new(s.pos.x, s.pos.y, s.pos.z, s.extent));
        write_vec4(
            out,
            base + 1,
            Vec4::new(
                s.dir.x,
                s.dir.y,
                s.secondary,
                encode_kind_strength(s.kind, s.strength),
            ),
        );
    }
}

/// Castaño (2010) load-time coverage-preserving alpha mipmap rescaler.
///
/// Preserves mip 0 and all RGB channels across every mip bit-for-bit, while binary-searching
/// a per-mip alpha scale on mips `1..mips` so pixel coverage at `alpha >= cutoff` matches
/// mip 0 (eliminating distant alpha-test foliage thinning without changing color).
pub(crate) fn castano_coverage_mips(
    rgba: &[u8],
    base_size: usize,
    mips: usize,
    cutoff: f32,
) -> Vec<u8> {
    let mut out = rgba.to_vec();
    if base_size == 0 || mips <= 1 {
        return out;
    }

    let mip0_bytes = base_size * base_size * 4;
    if rgba.len() < mip0_bytes {
        return out;
    }

    let cutoff_255 = cutoff.clamp(0.01, 0.99) * 255.0;
    let base_cov = {
        let mut covered = 0usize;
        for px in rgba[..mip0_bytes].chunks_exact(4) {
            if f32::from(px[3]) >= cutoff_255 {
                covered += 1;
            }
        }
        covered as f32 / (base_size * base_size) as f32
    };
    if base_cov <= 0.0 {
        return out;
    }

    let mut pos = mip0_bytes;
    for level in 1..mips {
        let n = (base_size >> level).max(1);
        let pixels = n * n;
        let end = pos + pixels * 4;
        if end > out.len() {
            break;
        }
        let slice = &mut out[pos..end];
        let mut hist = [0u32; 256];
        let mut non_zero = false;
        for px in slice.chunks_exact(4) {
            hist[usize::from(px[3])] += 1;
            non_zero |= px[3] > 0;
        }
        if non_zero {
            let max_scale = if n <= 4 { 2.2_f32 } else { 3.5_f32 };
            let mut lo = 0.75_f32;
            let mut hi = max_scale;
            let inv_pixels = 1.0 / pixels as f32;
            for _ in 0..16 {
                let mid = 0.5 * (lo + hi);
                let threshold = cutoff_255 / mid;
                let cov = if threshold <= 0.0 {
                    1.0
                } else if threshold >= 255.5 {
                    0.0
                } else {
                    let bin = threshold.floor() as usize;
                    let frac = threshold - bin as f32;
                    let mut count = (1.0 - frac) * hist[bin.min(255)] as f32;
                    for &h in hist.iter().skip((bin + 1).min(256)) {
                        count += h as f32;
                    }
                    count * inv_pixels
                };
                if cov < base_cov {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let scale = 0.5 * (lo + hi);
            for px in slice.chunks_exact_mut(4) {
                if px[3] > 0 {
                    px[3] = (f32::from(px[3]) * scale).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        pos = end;
    }
    debug_assert_eq!(pos, out.len());
    out
}

#[cfg(test)]
pub(crate) fn measure_mip_coverage(
    rgba: &[u8],
    base_size: usize,
    level: usize,
    cutoff: f32,
) -> f32 {
    let mut pos = 0usize;
    for l in 0..level {
        let n = (base_size >> l).max(1);
        pos += n * n * 4;
    }
    let n = (base_size >> level).max(1);
    let pixels = n * n;
    let slice = &rgba[pos..pos + pixels * 4];
    let cutoff_255 = cutoff.clamp(0.01, 0.99) * 255.0;
    let covered = slice
        .chunks_exact(4)
        .filter(|px| f32::from(px[3]) >= cutoff_255)
        .count();
    covered as f32 / pixels as f32
}

/// Shared Main-World foliage state coordinating the single `48 KiB` `FoliageStampBuffer`
/// and all registered `FoliageMaterial` handles (`grass`, `range_scrub`, `range_woods`).
#[derive(Resource)]
pub(crate) struct FoliageShared {
    pub(crate) stamp_buffer: Handle<ShaderBuffer>,
    handles: Vec<(FoliageLayer, Handle<FoliageMaterial>)>,
    last_stamps_rev: u64,
    last_generation: Option<u64>,
    last_sync_key: Option<FoliageSyncKey>,
    focus_xz: [f32; 2],
    dirty_handles: bool,
}

#[derive(Clone, Copy, PartialEq)]
struct FoliageSyncKey {
    biome: BiomeKind,
    sim_time_bits: u32,
    focus_bits: [u32; 2],
    pressure_bits: [[u32; 4]; 8],
    pressure_age_bits: [[u32; 4]; 2],
}

impl FoliageSyncKey {
    fn from_inputs(
        biome: BiomeKind,
        sim_time: f32,
        focus_xz: [f32; 2],
        pressure: [Vec4; 8],
        pressure_age: [Vec4; 2],
    ) -> Self {
        Self {
            biome,
            sim_time_bits: sim_time.to_bits(),
            focus_bits: [focus_xz[0].to_bits(), focus_xz[1].to_bits()],
            pressure_bits: pressure.map(|v| v.to_array().map(f32::to_bits)),
            pressure_age_bits: pressure_age.map(|v| v.to_array().map(f32::to_bits)),
        }
    }
}

impl FoliageShared {
    pub(crate) fn new(buffers: &mut Assets<ShaderBuffer>) -> Self {
        Self {
            stamp_buffer: buffers.add(default_foliage_stamp_buffer()),
            handles: Vec::new(),
            last_stamps_rev: 0,
            last_generation: None,
            last_sync_key: None,
            focus_xz: [0.0, 0.0],
            dirty_handles: true,
        }
    }

    pub(crate) fn set_focus_xz(&mut self, focus_xz: [f32; 2]) {
        self.focus_xz = focus_xz;
    }

    /// Create and register a `FoliageMaterial` sharing the global `FoliageStampBuffer`.
    pub(crate) fn create_material(
        &mut self,
        layer: FoliageLayer,
        base: StandardMaterial,
        biome: BiomeKind,
        gas: &GasInput,
        materials: &mut Assets<FoliageMaterial>,
    ) -> Handle<FoliageMaterial> {
        let env = FoliageEnv::for_layer(
            layer,
            biome,
            gas.params.world_quality.y,
            self.focus_xz,
            gas.params.pressure,
            gas.params.pressure_age,
        );
        let handle = materials.add(FoliageMaterial {
            base,
            extension: FoliageExt {
                env,
                stamps: self.stamp_buffer.clone(),
            },
        });
        self.handles.push((layer, handle.clone()));
        self.dirty_handles = true;
        handle
    }
}

/// Helper for isolated modules/tests where `FoliageShared` may or may not have been inserted.
pub(crate) fn make_foliage_material(
    layer: FoliageLayer,
    base: StandardMaterial,
    layout: Option<&RangeLayout>,
    gas: &GasInput,
    shared: Option<&mut FoliageShared>,
    materials: &mut Assets<FoliageMaterial>,
    buffers: Option<&mut Assets<ShaderBuffer>>,
) -> Handle<FoliageMaterial> {
    let biome = classify_biome(layout);
    if let Some(shared) = shared {
        return shared.create_material(layer, base, biome, gas, materials);
    }
    let stamp_handle = buffers
        .map(|b| b.add(default_foliage_stamp_buffer()))
        .unwrap_or_default();
    materials.add(FoliageMaterial {
        base,
        extension: FoliageExt {
            env: FoliageEnv::for_layer(
                layer,
                biome,
                gas.params.world_quality.y,
                [0.0, 0.0],
                gas.params.pressure,
                gas.params.pressure_age,
            ),
            stamps: stamp_handle,
        },
    })
}

/// Plugin registering `FOLIAGE_SHADER`, `MaterialPlugin<FoliageMaterial>`, `FoliageShared`,
/// and the `sync_foliage_env` synchronization system. Called from `grass::plugin`.
pub struct FoliagePlugin;

impl Plugin for FoliagePlugin {
    fn build(&self, app: &mut App) {
        if !app.world().contains_resource::<Assets<Shader>>() {
            app.init_asset::<Shader>();
        }
        let mut shader = Shader::from_wgsl(
            include_str!("foliage_ext.wgsl"),
            "embedded/foliage_ext.wgsl",
        );
        shader.validate_shader = ValidateShader::Enabled;
        app.world_mut()
            .resource_mut::<Assets<Shader>>()
            .insert(FOLIAGE_SHADER.id(), shader)
            .unwrap();
        if !app.world().contains_resource::<Assets<ShaderBuffer>>() {
            app.init_asset::<ShaderBuffer>();
        }
        app.add_plugins(MaterialPlugin::<FoliageMaterial>::default());
        let shared = {
            let mut buffers = app.world_mut().resource_mut::<Assets<ShaderBuffer>>();
            FoliageShared::new(&mut buffers)
        };
        app.insert_resource(shared);
        app.add_systems(
            PostUpdate,
            sync_foliage_env
                .after(world_quality::publish)
                .after(super::sync_grass)
                .after(super::super::range_woods::publish)
                .after(super::super::range_scrub::publish)
                .before(bevy::transform::TransformSystems::Propagate),
        );
    }
}

/// Sync `FoliageStampBuffer` (only on `stamps_revision` / generation change) and `FoliageEnv`
/// uniforms (only when wind, sim_time, focus, biome, or pressure slots change).
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_foliage_env(
    scene: Option<Res<Scene>>,
    gas: Option<Res<GasInput>>,
    camera: Query<(&Transform, &Projection), With<GasCamera>>,
    mut shared: ResMut<FoliageShared>,
    mut materials: ResMut<Assets<FoliageMaterial>>,
    mut buffers: ResMut<Assets<ShaderBuffer>>,
) {
    let (Some(scene), Some(gas)) = (scene, gas) else {
        return;
    };

    // 1. Sync compact 48 KiB FoliageStampBuffer ONLY when stamps_revision or scene generation changed.
    let stamps_changed = shared.last_generation != Some(scene.generation)
        || shared.last_stamps_rev != gas.ground_detail.stamps_revision;
    if stamps_changed {
        if let Some(mut buf) = buffers.get_mut(&shared.stamp_buffer) {
            let bytes = buf.data.get_or_insert_with(|| vec![0u8; STAMP_BUFFER_BYTES]);
            pack_foliage_stamps_into(&gas.ground_detail, bytes);
        }
        shared.last_generation = Some(scene.generation);
        shared.last_stamps_rev = gas.ground_detail.stamps_revision;
    }

    // 2. Keep near-ring fade center synced with camera focus (matches `grass.rs`).
    let focus_xz = super::camera_focus_xz(camera.iter().next(), &scene.sim);
    shared.focus_xz = focus_xz;

    let biome = classify_biome(scene.sim.layout.as_ref());
    let sim_time = gas.params.world_quality.y;
    let key = FoliageSyncKey::from_inputs(
        biome,
        sim_time,
        focus_xz,
        gas.params.pressure,
        gas.params.pressure_age,
    );

    if shared.last_sync_key == Some(key) && !shared.dirty_handles {
        return;
    }

    // Prune any dropped material handles and update live ones.
    shared
        .handles
        .retain(|(_, h)| materials.contains(h.id()));
    let handles = shared.handles.clone();
    for (layer, handle) in &handles {
        let next_env = FoliageEnv::for_layer(
            *layer,
            biome,
            sim_time,
            focus_xz,
            gas.params.pressure,
            gas.params.pressure_age,
        );
        if let Some(mat) = materials.get(handle) {
            if mat.extension.env == next_env {
                continue;
            }
        }
        if let Some(mut mat) = materials.get_mut(handle) {
            mat.extension.env = next_env;
        }
    }
    shared.last_sync_key = Some(key);
    shared.dirty_handles = false;
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{
        camera::RenderTarget,
        core_pipeline::prepass::{DepthPrepass, MotionVectorPrepass, NormalPrepass},
        material::descriptor::PipelineDescriptor,
        render::{
            RenderApp, RenderPlugin,
            pipelined_rendering::PipelinedRenderingPlugin,
            render_resource::{CachedPipelineState, PipelineCache, TextureFormat},
            settings::{Backends, WgpuSettings},
        },
        window::ExitCondition,
        winit::WinitPlugin,
    };

    #[test]
    fn foliage_ext_shader_static_invariants() {
        let wgsl = include_str!("foliage_ext.wgsl");
        assert!(!wgsl.contains('%'), "WGSL must contain zero signed % operators");
        assert!(
            !wgsl.contains("normalize("),
            "WGSL must use safe inverseSqrt helpers instead of normalize()"
        );
        assert!(wgsl.contains("@binding(100) var<uniform> foliage: FoliageEnv;"));
        assert!(wgsl.contains("@binding(101) var<storage, read> foliage_stamps: array<vec4<f32>>;"));
        assert!(wgsl.contains("#ifdef PREPASS_PIPELINE"));
        assert!(wgsl.contains("if p.w > 0.0"));
        assert!(wgsl.contains("MAX_BEND_RAD"));
        assert!(wgsl.contains("min(foliage.sss_tint.a, 0.35)"));
        assert!(wgsl.contains("min(sss_raw, 0.35)"));
        assert!(wgsl.contains("foliage_ring_fade("));
        assert!(wgsl.contains("sample_foliage_stamps("));
        assert!(STAMP_BUFFER_BYTES <= 64 * 1024);
    }

    #[test]
    fn foliage_stamp_buffer_stays_under_64kib_and_prioritizes_blasts_over_treads() {
        let mut detail = GroundDetail::default();
        // Push 1,200 tread stamps to exceed STAMP_MAX_COUNT (1,024), then push 4 Blast craters.
        for i in 0..1200u32 {
            detail.push_stamp(GroundStamp {
                pos: Vec3::new(100.0 + (i % 60) as f32 * 4.0, 32.0, 200.0 + (i / 60) as f32 * 4.0),
                extent: 6.0,
                dir: Vec2::X,
                secondary: 2.5,
                kind: StampKind::Tread,
                strength: 0.72,
                serial: 0,
            });
        }
        detail.push_stamp(GroundStamp {
            pos: Vec3::new(180.0, 32.0, 240.0),
            extent: 28.0,
            dir: Vec2::X,
            secondary: 12.0,
            kind: StampKind::Blast,
            strength: 0.90,
            serial: 0,
        });

        let mut bytes = Vec::new();
        pack_foliage_stamps_into(&detail, &mut bytes);
        assert_eq!(bytes.len(), STAMP_BUFFER_BYTES);
        assert!(bytes.len() <= 64 * 1024);

        let header = read_vec4(&bytes, 0);
        assert_eq!(header.w as usize, STAMP_MAX_COUNT);
        assert!(header.z > 0.0);

        // Slot 0 of STAMP_DATA_BASE must be the prioritized Blast crater (encoded >= 2.0).
        let s0_a = read_vec4(&bytes, STAMP_DATA_BASE);
        let s0_b = read_vec4(&bytes, STAMP_DATA_BASE + 1);
        assert!((s0_a.x - 180.0).abs() < 1e-4 && (s0_a.z - 240.0).abs() < 1e-4);
        assert!(s0_b.w >= 2.85, "expected prioritized Blast stamp at index 0, got {}", s0_b.w);

        // Cell covering (180, 240) must list stamp 0 in its spatial ref list.
        let cx = ((180.0 - header.x) * header.z).floor() as usize;
        let cz = ((240.0 - header.y) * header.z).floor() as usize;
        let cell_idx = cz * STAMP_GRID_SIDE + cx;
        let pair = read_vec4(&bytes, STAMP_GRID_BASE + (cell_idx >> 1));
        let (start, count) = if (cell_idx & 1) == 0 {
            (pair.x as usize, pair.y as usize)
        } else {
            (pair.z as usize, pair.w as usize)
        };
        assert!(count >= 1 && count <= STAMP_MAX_CELL_REFS);
        let rv = read_vec4(&bytes, STAMP_REFS_BASE + (start >> 2));
        let first_idx = rv.to_array()[start & 3] as usize;
        assert_eq!(first_idx, 0, "Blast stamp must occupy first spatial slot in its cell");
    }

    #[test]
    fn castano_coverage_mips_preserves_coverage_and_rgb_across_all_three_atlases() {
        let atlases: &[(&str, &[u8], f32)] = &[
            (
                "range-pines",
                include_bytes!("../../../../../../data/asset-studio/world/range-pines.rgba"),
                0.42,
            ),
            (
                "range-scrub",
                include_bytes!("../../../../../../data/asset-studio/world/range-scrub.rgba"),
                0.41,
            ),
            (
                "range-meadow",
                include_bytes!("../../../../../../data/asset-studio/world/range-meadow.rgba"),
                0.42,
            ),
        ];

        for &(name, src, cutoff) in atlases {
            let out = castano_coverage_mips(src, 1024, 11, cutoff);
            assert_eq!(out.len(), src.len(), "{name}: length changed");
            // Mip 0 must be 100% untouched.
            assert_eq!(
                &out[..1024 * 1024 * 4],
                &src[..1024 * 1024 * 4],
                "{name}: mip 0 modified"
            );
            // RGB must be 100% untouched across all 11 mips.
            for (p, q) in src.chunks_exact(4).zip(out.chunks_exact(4)) {
                assert_eq!(&p[..3], &q[..3], "{name}: RGB altered");
            }
            let cov0 = measure_mip_coverage(&out, 1024, 0, cutoff);
            assert!(cov0 > 0.05 && cov0 < 0.95, "{name}: unexpected mip0 cov={cov0}");
            for level in 1..=5 {
                let raw_cov = measure_mip_coverage(src, 1024, level, cutoff);
                let out_cov = measure_mip_coverage(&out, 1024, level, cutoff);
                let raw_err = (raw_cov - cov0).abs();
                let out_err = (out_cov - cov0).abs();
                assert!(
                    out_err <= raw_err + 0.015 && out_err < 0.06,
                    "{name} mip {level}: cov0={cov0:.4} raw={raw_cov:.4} castano={out_cov:.4}"
                );
            }
        }
    }

    #[test]
    fn foliage_biome_classifier_covers_all_9_battle_maps() {
        let cases: &[(&str, &str, BiomeKind)] = &[
            (
                "proving-ground-v2",
                include_str!("../../../../../../data/range-proving-ground-v2.ron"),
                BiomeKind::ProvingGround,
            ),
            (
                "basalt-rift",
                include_str!("../../../../../../data/range-basalt-rift.ron"),
                BiomeKind::VolcanicBasalt,
            ),
            (
                "caldera",
                include_str!("../../../../../../data/range-caldera.ron"),
                BiomeKind::VolcanicCaldera,
            ),
            (
                "alpine-pass",
                include_str!("../../../../../../data/range-alpine-pass.ron"),
                BiomeKind::AlpineGranite,
            ),
            (
                "wind-ridge",
                include_str!("../../../../../../data/range-wind-ridge.ron"),
                BiomeKind::AlpineGranite,
            ),
            (
                "quarries",
                include_str!("../../../../../../data/range-quarries.ron"),
                BiomeKind::QuarryIronstone,
            ),
            (
                "ore-junction",
                include_str!("../../../../../../data/range-ore-junction.ron"),
                BiomeKind::QuarryIronstone,
            ),
            (
                "kamenets-km",
                include_str!("../../../../../../data/range-kamenets-km.ron"),
                BiomeKind::TemperateLimestone,
            ),
            (
                "km",
                include_str!("../../../../../../data/range-km.ron"),
                BiomeKind::TemperateLimestone,
            ),
        ];
        for &(name, src, expected) in cases {
            let layout = RangeLayout::from_ron(src).expect(name);
            let actual = classify_biome(Some(&layout));
            assert_eq!(actual, expected, "map {name} biome mismatch");
            let sss = actual.sss_tint();
            assert!(sss.iter().all(|c| (0.0..=1.0).contains(c)));
        }
    }

    #[test]
    fn foliage_ext_shader_cache_naga_vulkan() {
        assert!(!include_str!("foliage_ext.wgsl").contains('%'));
        assert!(!include_str!("foliage_ext.wgsl").contains("normalize("));

        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .set(RenderPlugin {
                    render_creation: WgpuSettings {
                        backends: Some(Backends::VULKAN),
                        ..default()
                    }
                    .into(),
                    synchronous_pipeline_compilation: true,
                    ..default()
                })
                .disable::<WinitPlugin>()
                .disable::<PipelinedRenderingPlugin>()
                .disable::<bevy::log::LogPlugin>(),
        )
        .add_plugins(FoliagePlugin);

        while app.plugins_state() == bevy::app::PluginsState::Adding {
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();

        let world = app.world_mut();
        let mut images = world.resource_mut::<Assets<Image>>();
        let target_no_prepass = images.add(Image::new_target_texture(
            32,
            32,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
        let target_prepass = images.add(Image::new_target_texture(
            32,
            32,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
        let target_taa_prepass = images.add(Image::new_target_texture(
            32,
            32,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
        let atlas = images.add(render::tex::tile_image(
            render::look::Tile {
                size: 4,
                mips: 1,
                rgba: vec![200u8; 4 * 4 * 4],
            },
            true,
        ));

        let mut quad = Mesh::from(Rectangle::new(2.0, 2.0));
        let vc = quad.count_vertices();
        quad.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.4, 0.6, 0.25, 1.0]; vc]);
        let mesh = world.resource_mut::<Assets<Mesh>>().add(quad);

        let stamp_buf = world.resource::<FoliageShared>().stamp_buffer.clone();
        let masked_mat = world
            .resource_mut::<Assets<FoliageMaterial>>()
            .add(FoliageMaterial {
                base: StandardMaterial {
                    base_color_texture: Some(atlas),
                    alpha_mode: AlphaMode::Mask(0.42),
                    cull_mode: None,
                    perceptual_roughness: 0.95,
                    reflectance: 0.06,
                    ..default()
                },
                extension: FoliageExt {
                    env: FoliageEnv::for_layer(
                        FoliageLayer::GrassMeadow,
                        BiomeKind::ProvingGround,
                        1.25,
                        [0.0, 0.0],
                        [
                            Vec4::new(0.0, 0.0, 0.0, 25.0),
                            Vec4::new(5.0, 0.0, 0.0, -12.0),
                            Vec4::ZERO,
                            Vec4::ZERO,
                            Vec4::ZERO,
                            Vec4::ZERO,
                            Vec4::ZERO,
                            Vec4::ZERO,
                        ],
                        [Vec4::new(0.25, 0.0, 0.0, 0.0), Vec4::ZERO],
                    ),
                    stamps: stamp_buf.clone(),
                },
            });
        let opaque_mat = world
            .resource_mut::<Assets<FoliageMaterial>>()
            .add(FoliageMaterial {
                base: StandardMaterial {
                    alpha_mode: AlphaMode::Opaque,
                    cull_mode: None,
                    perceptual_roughness: 0.80,
                    reflectance: 0.22,
                    ..default()
                },
                extension: FoliageExt {
                    env: FoliageEnv::for_layer(
                        FoliageLayer::GrassBlades,
                        BiomeKind::AlpineGranite,
                        1.25,
                        [0.0, 0.0],
                        [Vec4::ZERO; 8],
                        [Vec4::ZERO; 2],
                    ),
                    stamps: stamp_buf,
                },
            });

        // Shadow-casting masked foliage (like `range_woods`) + non-shadow-casting opaque blades.
        world.spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(masked_mat),
            Transform::from_xyz(-0.8, 0.0, 0.0),
        ));
        world.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(opaque_mat),
            bevy::light::NotShadowCaster,
            Transform::from_xyz(0.8, 0.0, 0.0),
        ));
        world.spawn((
            DirectionalLight {
                shadow_maps_enabled: true,
                illuminance: 40_000.0,
                ..default()
            },
            Transform::from_xyz(6.0, 10.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
        ));
        // Camera 1: NO DepthPrepass.
        world.spawn((
            Camera3d::default(),
            Camera {
                order: 0,
                ..default()
            },
            RenderTarget::Image(target_no_prepass.into()),
            Transform::from_xyz(0.0, 1.5, 5.0).looking_at(Vec3::ZERO, Vec3::Y),
        ));
        // Camera 2: DepthPrepass + NormalPrepass (matches GasCamera!).
        world.spawn((
            Camera3d::default(),
            Camera {
                order: 1,
                ..default()
            },
            DepthPrepass,
            NormalPrepass,
            RenderTarget::Image(target_prepass.into()),
            Transform::from_xyz(0.0, 1.5, 5.0).looking_at(Vec3::ZERO, Vec3::Y),
        ));
        // Camera 3: DepthPrepass + NormalPrepass + MotionVectorPrepass (TAA path!).
        world.spawn((
            Camera3d::default(),
            Camera {
                order: 2,
                ..default()
            },
            DepthPrepass,
            NormalPrepass,
            MotionVectorPrepass,
            RenderTarget::Image(target_taa_prepass.into()),
            Transform::from_xyz(0.0, 1.5, 5.0).looking_at(Vec3::ZERO, Vec3::Y),
        ));

        let mut forward_ok = 0usize;
        let mut prepass_ok = 0usize;
        for frame in 0..20 {
            app.update();
            let cache = app.sub_app(RenderApp).world().resource::<PipelineCache>();
            forward_ok = 0;
            prepass_ok = 0;
            for pipeline in cache.pipelines() {
                let PipelineDescriptor::RenderPipelineDescriptor(d) = &pipeline.descriptor else {
                    continue;
                };
                let uses_vs = d.vertex.shader == FOLIAGE_SHADER;
                let uses_fs = d
                    .fragment
                    .as_ref()
                    .is_some_and(|f| f.shader == FOLIAGE_SHADER);
                if !uses_vs && !uses_fs {
                    continue;
                }
                let is_prepass = d
                    .vertex
                    .shader_defs
                    .iter()
                    .any(|def| def == &"PREPASS_PIPELINE".into());
                match &pipeline.state {
                    CachedPipelineState::Ok(_) => {
                        if is_prepass {
                            prepass_ok += 1;
                        } else {
                            forward_ok += 1;
                        }
                    }
                    CachedPipelineState::Err(e) => {
                        panic!("FoliageExt shader compilation failed (prepass={is_prepass}): {e:?}");
                    }
                    _ => {}
                }
            }
            if forward_ok >= 2 && prepass_ok >= 2 && frame >= 4 {
                return;
            }
        }
        panic!(
            "expected compiled forward ({forward_ok}) + prepass ({prepass_ok}) FoliageExt pipelines"
        );
    }
}
