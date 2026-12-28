//! Compact distant columns and acknowledged, immutable GPU upload patches.
//! Four solid spans retain empty space below foliage and roofs, and preserve
//! vertical voxel precision. This is presentation data, never collision data.
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

pub const MAX_SIDE: u32 = 2560;
pub const SPANS: usize = 4;
pub const MAX_COLUMN_WORDS: usize = SPANS * 2;
pub const WORDS: usize = MAX_SIDE as usize * MAX_SIDE as usize * MAX_COLUMN_WORDS;

pub fn column_words(height: u32) -> usize {
    SPANS * if height > 255 { 2 } else { 1 }
}

#[derive(Clone, Default)]
pub struct Uploads {
    pub revision: u64,
    pub patches: Vec<(usize, Arc<[u32]>)>,
    pub revisions: Vec<u64>,
    pub acknowledged: Arc<AtomicU64>,
}
impl Uploads {
    pub fn retire(&mut self) {
        let ack = self.acknowledged.load(Ordering::Acquire);
        if ack >= self.revision {
            self.patches.clear();
            self.revisions.clear();
        } else if self.revisions.len() == self.patches.len() {
            let cut = self.revisions.partition_point(|&rev| rev <= ack);
            if cut > 0 {
                self.patches.drain(..cut);
                self.revisions.drain(..cut);
            }
        }
    }
    pub fn push(&mut self, offset: usize, words: &[u32]) {
        self.retire();
        if self.revisions.len() != self.patches.len() {
            self.revisions = vec![self.revision; self.patches.len()];
        }
        if let Some(pos) = self
            .patches
            .iter()
            .position(|(off, prev)| *off == offset && prev.len() == words.len())
        {
            self.patches.remove(pos);
            self.revisions.remove(pos);
        }
        self.revision += 1;
        self.patches.push((offset, Arc::from(words)));
        self.revisions.push(self.revision);
    }
    pub fn unacknowledged_since(&self, ack: u64) -> Self {
        if ack >= self.revision {
            return Self {
                revision: self.revision,
                patches: Vec::new(),
                revisions: Vec::new(),
                acknowledged: self.acknowledged.clone(),
            };
        }
        let start = if self.revisions.len() == self.patches.len() {
            self.revisions.partition_point(|&rev| rev <= ack)
        } else {
            0
        };
        Self {
            revision: self.revision,
            patches: self.patches[start..].to_vec(),
            revisions: if self.revisions.len() == self.patches.len() {
                self.revisions[start..].to_vec()
            } else {
                Vec::new()
            },
            acknowledged: self.acknowledged.clone(),
        }
    }
}

pub fn grid(size: [u32; 3]) -> [u32; 3] {
    let step = size[0].max(size[2]).div_ceil(MAX_SIDE).max(4);
    [size[0].div_ceil(step), size[2].div_ceil(step), step]
}

pub fn encode(column: &[u16]) -> [u32; MAX_COLUMN_WORDS] {
    encode_inner(column, true)
}

/// Encode display IDs exactly once. In particular 10 is damaged steel,
/// not raw sand, and 14 is exposed ironstone, not liquid concrete.
pub fn encode_presentation(column: &[u16]) -> [u32; MAX_COLUMN_WORDS] {
    encode_inner(column, false)
}

/// Common four-bit terrain ABI, used by streaming, live edits, props and LOD.
/// 0 and 15 are reserved for air and actors. A world voxel cannot be fuel
/// (9, inventory) or water (11, separate volume). Simulation IDs stay intact.
/// Hot flows share a glowing crust; cold vitrified sand shares the weathered
/// mineral finish. Detached fragments still use their full physical material.
#[inline]
pub const fn terrain_nibble(raw: u16) -> u32 {
    match raw {
        0..=8 | 12 => raw as u32,
        10 => 8,
        13 | 14 | 16 => 13,
        17 => 14, // ferrite
        18 => 9,  // rich ore
        19 => 11, // energy seam
        _ => 6,   // unknown solid: never make an ore, actor or adjacent nibble
    }
}

#[inline]
fn remap_material(raw: u16, remap_raw: bool) -> u32 {
    if remap_raw { terrain_nibble(raw) } else { u32::from(raw).min(14) }
}

#[inline]
fn is_ground(m: u32) -> bool {
    matches!(m, 1 | 6..=9 | 11 | 14)
}

#[inline]
fn push_span(
    stack: &mut [[u32; 5]; 8],
    len: &mut usize,
    spill: &mut Option<Vec<[u32; 5]>>,
    y0: u32,
    y1: u32,
    mat: u32,
) {
    let last = if let Some(v) = spill.as_mut() {
        v.last_mut()
    } else if *len > 0 {
        Some(&mut stack[*len - 1])
    } else {
        None
    };
    if let Some(last) = last {
        // Geometry follows uninterrupted natural support, including thin
        // granite paint. Raw sand is now 8. Palette 10 is damaged steel.
        if last[1] == y0 && (last[3] == mat || (is_ground(last[3]) && is_ground(mat))) {
            if last[3] != mat {
                last[4] = y0;
            }
            last[1] = y1;
            last[3] = mat;
            return;
        }
    }
    let entry = [y0, y1, mat, mat, y0];
    if let Some(v) = spill.as_mut() {
        v.push(entry);
    } else if *len < stack.len() {
        stack[*len] = entry;
        *len += 1;
    } else {
        let mut v = Vec::with_capacity(16);
        v.extend_from_slice(&stack[..*len]);
        v.push(entry);
        *spill = Some(v);
    }
}

fn encode_inner(column: &[u16], remap_raw: bool) -> [u32; MAX_COLUMN_WORDS] {
    assert!(column.len() <= u16::MAX as usize);
    // [bottom, exclusive top, body material, cap material, cap bottom].
    // Stack buffer eliminates 6.25M heap allocs per map load; 8-lane chunk scan
    // lets LLVM auto-vectorize air-skip (`[0; 8]`) and uniform solid runs (`[m; 8]`).
    let mut stack = [[0u32; 5]; 8];
    let mut len = 0usize;
    let mut spill: Option<Vec<[u32; 5]>> = None;

    let mut y = 0u32;
    let mut chunks = column.chunks_exact(8);
    for chunk in &mut chunks {
        if chunk == [0u16; 8] {
            y += 8;
            continue;
        }
        let first = chunk[0];
        if first != 0 && chunk == [first; 8] {
            let mat = remap_material(first, remap_raw);
            push_span(&mut stack, &mut len, &mut spill, y, y + 8, mat);
            y += 8;
            continue;
        }
        for (i, &raw) in chunk.iter().enumerate() {
            if raw != 0 {
                let mat = remap_material(raw, remap_raw);
                let yi = y + i as u32;
                push_span(&mut stack, &mut len, &mut spill, yi, yi + 1, mat);
            }
        }
        y += 8;
    }
    for &raw in chunks.remainder() {
        if raw != 0 {
            let mat = remap_material(raw, remap_raw);
            push_span(&mut stack, &mut len, &mut spill, y, y + 1, mat);
        }
        y += 1;
    }

    let (runs_slice, final_len): (&[[u32; 5]], usize) = if let Some(mut runs) = spill {
        while runs.len() > SPANS {
            // Prefer losing a material boundary inside solid matter, never fill
            // the air below a canopy to save a slot.
            if let Some(i) = (0..runs.len() - 1)
                .filter(|&i| runs[i][1] == runs[i + 1][0])
                .min_by_key(|&i| runs[i + 1][1] - runs[i][0])
            {
                let top = runs.remove(i + 1);
                runs[i][1] = top[1];
                runs[i][3] = top[3];
                runs[i][4] = top[4];
            } else {
                let i = (0..runs.len())
                    .min_by_key(|&i| runs[i][1] - runs[i][0])
                    .unwrap();
                runs.remove(i);
            }
        }
        let n = runs.len();
        stack[..n].copy_from_slice(&runs);
        (&stack[..n], n)
    } else {
        while len > SPANS {
            if let Some(i) = (0..len - 1)
                .filter(|&i| stack[i][1] == stack[i + 1][0])
                .min_by_key(|&i| stack[i + 1][1] - stack[i][0])
            {
                let top = stack[i + 1];
                stack[i][1] = top[1];
                stack[i][3] = top[3];
                stack[i][4] = top[4];
                stack.copy_within(i + 2..len, i + 1);
                len -= 1;
            } else {
                let i = (0..len)
                    .min_by_key(|&i| stack[i][1] - stack[i][0])
                    .unwrap();
                stack.copy_within(i + 1..len, i);
                len -= 1;
            }
        }
        (&stack[..len], len)
    };

    let mut words = [0; MAX_COLUMN_WORDS];
    let surface = final_len.saturating_sub(1) as u32;
    for (i, &r) in runs_slice.iter().enumerate() {
        if column.len() > 255 {
            // The spare byte indexes the exposed interface. A buried cave
            // or foundation can change its slot independently in each column.
            words[i * 2] = r[0] | r[1] << 16;
            words[i * 2 + 1] = r[2] | r[3] << 4 | r[4] << 8 | surface << 24;
        } else {
            words[i] = r[0] | r[1] << 8 | r[2] << 16 | r[3] << 20 | r[4] << 24;
        }
    }
    words
}

/// Bits 24..25 of a wide material word index the last solid run. Bit
/// 31 records that a pristine natural top agrees with a fine heightfield.
/// Never attach it to the compact format, walls, or a suspended roof.
pub const AUTHORED_SURFACE: u32 = 1 << 31;

// A wide column uses bits 26..30 of its first material word for the
// excavated interval (two dm per step, rounded up). A prefix of 31
// extends into the spare five bits of each remaining material word,
// even when the bounds word for that run is zero. Match distant_loss.
// The decoded bounds, palette, run index and continuity bit stay intact.
const LOSS_MASK: u32 = 31 << 26;

pub fn mark_excavation(words: &mut [u32], height: u32) {
    if words.len() != MAX_COLUMN_WORDS {
        return;
    }
    let top = words[0] >> 16;
    let m = words[1];
    // Reclassifying the same wide column can also *remove* a previous cut.
    // In that case write zero through the same path, including the tail.
    let exposed = top >= 3
        && top < height
        && words[0] & 65535 == 0
        && is_ground(m & 15)
        && is_ground((m >> 4) & 15)
        && m & AUTHORED_SURFACE == 0
        // Leave tunnels beneath a natural roof unmarked.
        && !words[2..].chunks_exact(2).any(|p| {
            let start = p[0] & 65535;
            start > 0 && start < height && (is_ground(p[1] & 15) || is_ground((p[1] >> 4) & 15))
        });
    let steps = if exposed { (height - top).div_ceil(2) } else { 0 };
    words[1] = (m & !LOSS_MASK) | (steps.min(31) << 26);
    if steps > 31 || m & LOSS_MASK == LOSS_MASK {
        // The extra 15 bits cover the entire 16-bit vertical range.
        let mut extra = steps.saturating_sub(31);
        for tail in words[3..].iter_mut().step_by(2) {
            *tail = (*tail & !LOSS_MASK) | ((extra & 31) << 26);
            extra >>= 5;
        }
    }
}

pub fn mark_surface(words: &mut [u32], height: u32) {
    if words.len() != MAX_COLUMN_WORDS || height == 0 {
        return;
    }
    for pair in words.chunks_exact_mut(2) {
        let y = pair[0];
        let m = pair[1];
        if y >> 16 == height
            && y & 65535 == 0
            && m & LOSS_MASK == 0
            && is_ground(m & 15)
            && is_ground((m >> 4) & 15)
        {
            pair[1] |= AUTHORED_SURFACE;
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn material(words: [u32; MAX_COLUMN_WORDS], height: u32, y: u32) -> u32 {
        for i in 0..SPANS {
            let [bottom, top, body, cap, boundary] = if height > 255 {
                let lo = words[i * 2];
                let hi = words[i * 2 + 1];
                [lo & 65535, lo >> 16, hi & 15, (hi >> 4) & 15, (hi >> 8) & 65535]
            } else {
                let w = words[i];
                [
                    w & 255,
                    (w >> 8) & 255,
                    (w >> 16) & 15,
                    (w >> 20) & 15,
                    w >> 24,
                ]
            };
            if y >= bottom && y < top {
                return if y >= boundary { cap } else { body };
            }
        }
        0
    }
    #[test]
    fn only_a_single_supported_upland_cut_can_cross_the_distant_shelf_guard() {
        let common = include_str!("../terrain_common.wgsl");
        assert!(common.contains("continuous=continuous && cap_continuity(w);"));
        assert!(common.contains("p.terrain_wrap.w-1.+64."));
        assert!(common.contains("(w.y&0x03000000u)==0u && (w.y&0x7c000000u)!=0u"));
        for src in [common, include_str!("../terrain_prepass.wgsl"), include_str!("../gas_draw.wgsl")] {
            assert!(src.contains("cap_continuity(word)"));
        }
        let eligible = |words: [u32; MAX_COLUMN_WORDS], ground: u32| {
            let w = words[0];
            let m = words[1];
            (m & AUTHORED_SURFACE != 0)
                || (w >> 16 >= ground + 64
                    && w & 65535 == 0
                    && m & (3 << 24) == 0
                    && m & LOSS_MASK != 0)
        };
        let mut column = [0; 1024];
        column[..470].fill(6);
        let mut rock = encode_presentation(&column);
        assert!(!eligible(rock, 272));
        mark_excavation(&mut rock, 513);
        assert_eq!(rock[1] & AUTHORED_SURFACE, 0);
        assert!(eligible(rock, 272));
        assert!(eligible(rock, 406));
        assert!(!eligible(rock, 407));
        column[580..585].fill(2);
        let mut roof = encode_presentation(&column);
        mark_excavation(&mut roof, 513);
        assert_ne!(roof[1] & LOSS_MASK, 0);
        assert!(!eligible(roof, 272));
        column[580..585].fill(0);
        column[..30].fill(0);
        let mut bridge = encode_presentation(&column);
        mark_excavation(&mut bridge, 513);
        assert!(!eligible(bridge, 272));
    }

    #[test]
    fn damage_bits_survive_a_high_roof_without_changing_or_exposing_it() {
        let mut column = [0; 1024];
        column[..470].fill(1);
        column[469] = 6;
        column[570..575].fill(2);
        let mut words = encode_presentation(&column);
        let initial = words;
        for original in [0, 369, 470] {
            mark_excavation(&mut words, original);
            assert_eq!(initial, words);
        }
        for (original, code) in [(471, 1), (513, 22), (540, 31)] {
            mark_excavation(&mut words, original);
            assert_eq!(words[1], initial[1] | code << 26);
            assert_eq!((words[1] >> 24) & 3, 1);
            assert_eq!(words[1] & AUTHORED_SURFACE, 0);
            assert_eq!(words[0], initial[0]);
            assert_eq!(words[2], initial[2]);
            assert_eq!(words[3], initial[3] | (original - 470).div_ceil(2).saturating_sub(31) << 26);
            assert_eq!(words[4..], initial[4..]);
            mark_surface(&mut words, 470);
            assert_eq!(words[1] & AUTHORED_SURFACE, 0);
        }
        column[505..513].fill(6);
        let mut roof = encode_presentation(&column);
        let old = roof;
        mark_excavation(&mut roof, 513);
        assert_eq!(roof, old);

        let mut compact = encode_presentation(&[1; 100]);
        let old = compact;
        mark_excavation(&mut compact[..SPANS], 120);
        assert_eq!(compact, old);
    }

    #[test]
    fn reclassifying_a_cut_clears_all_depth_bits_before_reusing_the_record() {
        let clean = [200 << 16, 17, 0, 0, 0, 0, 0, 0];
        for depth in [1, 62, 80, 65000] {
            for reference in [0, 190, 200] {
                let mut words = clean;
                mark_excavation(&mut words, 200 + depth);
                assert_ne!(words[1] & LOSS_MASK, 0);
                mark_excavation(&mut words, reference);
                assert_eq!(words, clean);
            }
        }
        let mut ledge = [200 << 16, 17 | (1 << 24), 310 << 16 | 300, 17 | (1 << 24), 0, 0, 0, 0];
        let before = ledge;
        mark_excavation(&mut ledge, 280);
        assert_ne!(ledge, before);
        mark_excavation(&mut ledge, 311);
        assert_eq!(ledge, before);
    }

    #[test]
    fn exposed_depth_at_a_lip_never_wraps_or_creates_a_solid_run() {
        let read = |words: &[u32; MAX_COLUMN_WORDS]| {
            let code = |i: usize| (words[2 * i + 1] >> 26) & 31;
            let steps = if code(0) == 31 {
                31 + code(1) + (code(2) << 5) + (code(3) << 10)
            } else {
                code(0)
            };
            2 * steps
        };
        // Include a column with a suspended deck and both canopy runs,
        // plus one in which the overflow words belong to empty slots.
        for runs in 1..=4 {
            let mut column = [0; 1024];
            column[..192].fill(1);
            column[190..192].fill(6);
            for j in 1..runs {
                column[290 + j * 10..295 + j * 10].fill([0, 2, 4, 5][j]);
            }
            let initial = encode_presentation(&column);
            let mut words = initial;
            for dy in (1..=65535 - 192).rev() {
                mark_excavation(&mut words, 192 + dy);
                assert_eq!(read(&words), dy + (dy & 1));
                for (i, (&a, &b)) in initial.iter().zip(&words).enumerate() {
                    let allowed = if i & 1 == 1 { LOSS_MASK } else { 0 };
                    assert_eq!((a ^ b) & !allowed, 0);
                }
                if dy <= 62 {
                    assert_eq!(words[2..], initial[2..]);
                }
            }
        }
    }

    #[test]
    fn only_a_matching_supported_top_receives_the_continuity_bit() {
        let mut column = [0; 1024];
        column[..387].fill(1);
        column[386] = 6;
        column[427..431].fill(2);
        let mut words = encode_presentation(&column);
        let original = words;
        for bad in [0, 386, 388, 431] {
            mark_surface(&mut words, bad);
            assert_eq!(words, original);
        }
        mark_surface(&mut words, 387);
        assert_eq!(words[1], original[1] | AUTHORED_SURFACE);
        assert_eq!((words[1] >> 24) & 3, 1);
        words[1] &= !AUTHORED_SURFACE;
        assert_eq!(words, original);
        for bad in [2, 3, 4, 5, 10, 12, 13] {
            column[386] = bad;
            words = encode_presentation(&column);
            let unchanged = words;
            mark_surface(&mut words, 387);
            assert_eq!(words, unchanged);
        }
        column[386] = 6;
        column[112] = 0;
        words = encode_presentation(&column);
        let unchanged = words;
        mark_surface(&mut words, 387);
        assert_eq!(words, unchanged);
        let mut compact = encode_presentation(&[1; 64]);
        let unchanged = compact;
        mark_surface(&mut compact[..SPANS], 64);
        assert_eq!(compact, unchanged);
    }
    #[test]
    fn ore_columns_keep_ground_support_across_covered_and_exposed_seams() {
        for (physical, code) in [(17, 14), (18, 9), (19, 11)] {
            for buried in [true, false] {
                let mut column = [0; 320];
                column[..24].fill(6);
                column[10..if buried { 14 } else { 24 }].fill(physical);
                let mut words = encode(&column);
                let mapped = column.map(|m| terrain_nibble(m) as u16);
                assert_eq!(words, encode_presentation(&mapped));
                assert_eq!(words[0], 24 << 16);
                assert!(words[2..].iter().all(|w| *w == 0));
                mark_surface(&mut words, 24);
                assert_ne!(words[1] & AUTHORED_SURFACE, 0);
                assert_eq!(material(words, 320, 23), if buried { 6 } else { code });
                column[8] = 0;
                let mut cut = encode(&column);
                mark_surface(&mut cut, 24);
                assert!(cut.chunks_exact(2).all(|p| p[1] & AUTHORED_SURFACE == 0));
            }
        }
        let ore = [17, 18, 19].map(terrain_nibble);
        for id in 0..17 {
            assert!(!ore.contains(&terrain_nibble(id)), "false seam for {id}");
        }
        assert!((0..=u16::MAX).all(|id| terrain_nibble(id) < 15));
    }

    #[test]
    fn distant_pg2_granite_has_full_support_at_the_ridge_stencil() {
        // Exclusive surface heights around (5514, 4530), sampled every 4 voxels.
        let heights = [477, 477, 478, 483, 484, 484, 490, 490, 491];
        let mut dh = [0.0_f32; 9];
        for (i, top) in heights.into_iter().enumerate() {
            let mut column = [0; 1024];
            column[..top - 1].fill(1);
            column[top - 1] = 6;
            let words = encode_presentation(&column);
            assert_eq!(words, encode(&column));
            assert_eq!(words[0], (top as u32) << 16);
            assert_eq!(words[1], 0x61 | ((top as u32 - 1) << 8));
            assert_eq!(words[2..], [0; 6]);
            assert_eq!(material(words, 1024, top as u32 - 2), 1);
            assert_eq!(material(words, 1024, top as u32 - 1), 6);
            assert_eq!(material(words, 1024, top as u32), 0);
            let depth = (words[0] >> 16) - (words[0] & 65535);
            assert!(depth >= 2 * 4);
            dh[i] = ((words[0] >> 16) as f32 - 484.0) / 4.0;
            assert!(dh[i].abs() <= 4.5);
        }
        for i in 0..4 {
            let (a, b) = (dh[i], dh[8 - i]);
            assert!((a - b).abs() <= 3.5 || (a + b).abs() <= 3.8);
        }
    }

    #[test]
    fn distant_caps_stop_at_air_architecture_and_damage() {
        for height in [192, 1024] {
            for barrier in [0, 2, 3, 4, 5, 10, 12, 13] {
                let mut column = vec![0; height];
                column[..32].fill(1);
                column[32] = 6;
                column[33..37].fill(barrier);
                column[37..48].fill(6);
                column[48] = 7;
                column[55] = 8; // unsupported overhang
                let words = encode_presentation(&column);
                let first_top = if height > 255 { words[0] >> 16 } else { (words[0] >> 8) & 255 };
                assert_eq!(first_top, 33);
                for (y, &m) in column.iter().enumerate() {
                    assert_eq!(material(words, height as u32, y as u32), u32::from(m));
                }
            }
        }
    }

    #[test]
    fn physical_sand_keeps_ochre_presentation_in_distant_columns() {
        let mut column = [0; 192];
        column[..20].fill(1);
        column[20..24].fill(10);
        let words = encode(&column);
        for y in 20..24 {
            assert_eq!(material(words, 192, y), 8);
        }
    }
    #[test]
    fn ground_surface_roof_and_empty_space_keep_exact_heights() {
        let mut column = [0; 192];
        column[..20].fill(1);
        column[20] = 7;
        column[39..41].fill(3);
        column[62..78].fill(4);
        let words = encode(&column);
        for (y, m) in column.into_iter().enumerate() {
            assert_eq!(material(words, 192, y as u32), u32::from(m));
        }
    }
    #[test]
    fn deep_editor_columns_preserve_top_voxels_caves_and_material_boundaries() {
        for height in [255, 256, 448, 16384] {
            let mut column = vec![0; height];
            let ground = if height == 448 { 272 } else { 80 };
            column[..ground - 1].fill(1);
            column[ground - 1] = 7;
            column[height - 12..height - 10].fill(3);
            column[height - 6..].fill(4);
            let words = encode(&column);
            for (y, &m) in column.iter().enumerate() {
                assert_eq!(
                    material(words, height as u32, y as u32),
                    u32::from(m),
                    "height={height}, y={y}"
                );
            }
            assert_eq!(material(words, height as u32, height as u32), 0);
        }
        assert_eq!(column_words(255), 4);
        assert_eq!(column_words(256), 8);
    }
    #[test]
    fn map_sizes_have_bounded_storage_and_cover_the_last_column() {
        for size in [
            [10_000, 192, 10_000],
            [100_000, 192, 100_000],
            [1281, 192, 2499],
        ] {
            let [nx, nz, step] = grid(size);
            assert!(nx <= MAX_SIDE && nz <= MAX_SIDE);
            assert!(nx * step >= size[0] && nz * step >= size[2]);
            assert!((nx as usize * nz as usize * column_words(size[1])) <= WORDS);
        }
        assert_eq!(grid([10_000, 192, 10_000]), [2500, 2500, 4]);
    }
    #[test]
    fn pending_uploads_survive_delayed_render_frames() {
        let mut u = Uploads::default();
        u.push(0, &[7; 4]);
        let extracted = u.clone();
        u.push(4, &[8; 4]);
        extracted
            .acknowledged
            .store(extracted.revision, Ordering::Release);
        u.retire();
        assert_eq!(u.patches.len(), 1);
        assert_eq!(u.patches[0].0, 4);
        assert_eq!(&*u.patches[0].1, &[8; 4]);
        u.acknowledged.store(u.revision, Ordering::Release);
        u.retire();
        assert!(u.patches.is_empty());
    }

    #[test]
    fn simd_chunked_encode_matches_scalar_reference_bit_for_bit() {
        fn reference(column: &[u16], remap_raw: bool) -> [u32; MAX_COLUMN_WORDS] {
            let mut runs: Vec<[u32; 5]> = Vec::new();
            for (y, &mat) in column.iter().enumerate() {
                if mat == 0 {
                    continue;
                }
                let y = y as u32;
                let mat = remap_material(mat, remap_raw);
                if let Some(last) = runs.last_mut() {
                    if last[1] == y && (last[3] == mat || (is_ground(last[3]) && is_ground(mat))) {
                        if last[3] != mat {
                            last[4] = y;
                        }
                        last[1] = y + 1;
                        last[3] = mat;
                        continue;
                    }
                }
                runs.push([y, y + 1, mat, mat, y]);
            }
            while runs.len() > SPANS {
                if let Some(i) = (0..runs.len() - 1)
                    .filter(|&i| runs[i][1] == runs[i + 1][0])
                    .min_by_key(|&i| runs[i + 1][1] - runs[i][0])
                {
                    let top = runs.remove(i + 1);
                    runs[i][1] = top[1];
                    runs[i][3] = top[3];
                    runs[i][4] = top[4];
                } else {
                    let i = (0..runs.len())
                        .min_by_key(|&i| runs[i][1] - runs[i][0])
                        .unwrap();
                    runs.remove(i);
                }
            }
            let mut words = [0; MAX_COLUMN_WORDS];
            let surface = runs.len().saturating_sub(1) as u32;
            for (i, r) in runs.into_iter().enumerate() {
                if column.len() > 255 {
                    words[i * 2] = r[0] | r[1] << 16;
                    words[i * 2 + 1] = r[2] | r[3] << 4 | r[4] << 8 | surface << 24;
                } else {
                    words[i] = r[0] | r[1] << 8 | r[2] << 16 | r[3] << 20 | r[4] << 24;
                }
            }
            words
        }

        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed >> 32
        };
        for &len in &[192usize, 255, 256, 261, 1024, 1280] {
            for case in 0..40 {
                let mut col = vec![0u16; len];
                if case == 0 {
                    // > 8 disjoint spans to exercise spill path
                    for k in 0..14 {
                        let y = (k * 13).min(len - 1);
                        col[y] = (k % 15 + 1) as u16;
                    }
                } else if case == 1 {
                    // Uniform solid + ground cap + air
                    col[..len / 2].fill(1);
                    col[len / 2 - 1] = 7;
                } else {
                    let mut y = 0;
                    while y < len {
                        let run = ((next() % 24) + 1) as usize;
                        let mat = if next() % 3 == 0 { 0 } else { (next() % 18) as u16 };
                        for v in &mut col[y..(y + run).min(len)] {
                            *v = mat;
                        }
                        y += run;
                    }
                }
                for remap_raw in [false, true] {
                    assert_eq!(
                        encode_inner(&col, remap_raw),
                        reference(&col, remap_raw),
                        "mismatch len={len} case={case} remap_raw={remap_raw}"
                    );
                }
            }
        }
    }
}
