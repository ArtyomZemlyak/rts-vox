//! Pristine ground above an excavated column, independent of the last camera.
//! Cache only touched 32² tiles. The terrain window is at most 1280² and may
//! straddle a tile boundary, so 41² tagged slots never alias inside one view.
//! This describes the generator, not the live terrain or collision state.
use super::{canopy, TerrainWindow};
use std::sync::Arc;
use voxel::{store::CS, world::World};

pub(super) const BASE: usize = canopy::BASE + canopy::WORDS;
const SIDE: u32 = CS as u32;
const MAX_SPAN: u32 = 1280;
const STRIDE: u32 = MAX_SPAN / SIDE + 1;
const SLOTS: usize = (STRIDE * STRIDE) as usize;
const PAGE: usize = 2 + CS * CS / 2;
pub(super) const WORDS: usize = PAGE * SLOTS;
// A cold start on a heavily mined save must not regenerate the whole view.
const LOAD_PAGES: usize = 16;

type Tile = [u32; 2];
type Page = Arc<[u32; PAGE]>;

fn slot([x, z]: Tile) -> usize {
    (x % STRIDE + STRIDE * (z % STRIDE)) as usize
}

fn tag([x, z]: Tile) -> Tile {
    [x + 1, z + 1]
}

fn tile(page: &Page) -> Tile {
    [page[0] - 1, page[1] - 1]
}

fn read_page(world: &World, at: Tile) -> Page {
    let [x, z] = at.map(|c| c * SIDE);
    let mut data = [0u32; PAGE];
    data[..2].copy_from_slice(&tag(at));
    for dz in 0..SIDE {
        for dx in 0..SIDE {
            // Generator heights are exclusive, just like RAW_HEIGHT. Zero
            // also indicates an absent generator or a partial map boundary.
            let h = world
                .soil_height(x + dx, z + dz)
                .and_then(|v| u16::try_from(v).ok())
                .unwrap_or_default();
            let i = (dx + dz * SIDE) as usize;
            data[2 + i / 2] |= u32::from(h) << (16 * (i % 2));
        }
    }
    Arc::new(data)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Scan {
    first: Tile,
    last: Tile,
    touched: usize,
    epoch: u64,
}

#[derive(Clone, Default)]
pub struct Heights {
    pages: Arc<Vec<Option<Page>>>,
    source: Option<(u64, [u32; 3])>,
    last: Option<Scan>,
    todo: Vec<Tile>,
}

impl Heights {
    pub fn sync(&mut self, world: &World, generation: u64, window: TerrainWindow, enabled: bool) {
        let touched = world.touched_chunks();
        let [ox, _, oz] = window.origin;
        let [nx, _, nz] = window.dims;
        if !enabled
            || touched == 0
            || ox < 0
            || oz < 0
            || nx == 0
            || nz == 0
            || nx > MAX_SPAN
            || nz > MAX_SPAN
            || (ox as u32) + nx > world.nx
            || (oz as u32) + nz > world.nz
        {
            if self.source.is_some() {
                *self = Self::default();
            }
            return;
        }
        let source = (generation, [world.nx, world.ny, world.nz]);
        if self.source != Some(source) {
            self.pages = Arc::new(vec![None; SLOTS]);
            self.source = Some(source);
            self.last = None;
        }
        let first = [ox as u32 / SIDE, oz as u32 / SIDE];
        let last = [(ox as u32 + nx - 1) / SIDE, (oz as u32 + nz - 1) / SIDE];
        let scan = Scan {
            first,
            last,
            touched,
            epoch: world.mutation_epoch(),
        };
        if self.last != Some(scan) {
            self.todo.clear();
            for z in first[1]..=last[1] {
                for x in first[0]..=last[0] {
                    let at = [x, z];
                    if self.pages[slot(at)].as_ref().is_some_and(|p| tile(p) == at) {
                        continue;
                    }
                    if (0..world.ny).step_by(CS).any(|y| {
                        world
                            .chunk_of(x * SIDE, y, z * SIDE)
                            .is_some_and(|i| !world.chunk_fresh(i))
                    }) {
                        self.todo.push(at);
                    }
                }
            }
            if self.todo.len() > LOAD_PAGES {
                // A pop visits tiles closest to the camera focus first.
                self.todo.sort_unstable_by_key(|&[x, z]| {
                    let dx = (2 * x).abs_diff(first[0] + last[0]);
                    let dz = (2 * z).abs_diff(first[1] + last[1]);
                    std::cmp::Reverse(dx * dx + dz * dz)
                });
            }
            self.last = Some(scan);
        }
        if self.todo.is_empty() {
            return;
        }
        let pages = Arc::make_mut(&mut self.pages);
        for _ in 0..LOAD_PAGES {
            let Some(at) = self.todo.pop() else { break };
            pages[slot(at)] = Some(read_page(world, at));
        }
    }

    pub(super) fn active(&self) -> bool {
        !self.pages.is_empty()
    }

    pub(super) fn extracted(&self) -> Self {
        Self {
            pages: self.pages.clone(),
            source: None,
            last: None,
            todo: Vec::new(),
        }
    }

    // Compare against the last actual upload. Intermediate extractions can
    // be dropped while pipelines compile or the terrain window is replaced.
    pub(super) fn updates(&self, before: &Self, mut upload: impl FnMut(usize, &[u32], Tile)) {
        if Arc::ptr_eq(&self.pages, &before.pages) {
            return;
        }
        for i in 0..self.pages.len().max(before.pages.len()) {
            let old = before.pages.get(i).and_then(Option::as_ref);
            let page = self.pages.get(i).and_then(Option::as_ref);
            let start = BASE + i * PAGE;
            match (old, page) {
                (Some(a), Some(b)) if Arc::ptr_eq(a, b) => (),
                (_, Some(p)) => upload(start, &p[..], tile(p)),
                (Some(p), None) => upload(start, &[0, 0], tile(p)),
                (None, None) => (),
            }
        }
    }
}

// One physical brick per 8x8 column tile triggers the existing relief + halo
// pass even when a deferred reference arrives without a new terrain edit.
pub(super) fn mark_columns(bits: &mut [u64], window: TerrainWindow, at: Tile) -> bool {
    let [ox, _, oz] = window.origin.map(|c| c as u32);
    let [nx, ny, nz] = window.dims;
    let [x0, z0] = at.map(|c| c * SIDE);
    let mut marked = false;
    for z in (z0..z0 + SIDE).step_by(8) {
        if z < oz || z >= oz + nz {
            continue;
        }
        for x in (x0..x0 + SIDE).step_by(8) {
            if x < ox || x >= ox + nx {
                continue;
            }
            let i = ((x % nx) / 8 + (nx / 8) * (ny / 8) * ((z % nz) / 8)) as usize;
            bits[i / 64] |= 1u64 << (i % 64);
            marked = true;
        }
    }
    marked
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel::world::{Edit, Generator};

    struct Hills(u32);
    impl Generator for Hills {
        fn material(&self, x: u32, y: u32, z: u32) -> u16 {
            u16::from(y < self.0 + x % 2 + z % 3)
        }
        fn soil_height(&self, x: u32, z: u32) -> Option<u32> {
            (x != 7).then_some(self.0 + x % 2 + z % 3)
        }
    }

    fn lookup(map: &Heights, x: u32, z: u32) -> u32 {
        let q = [x / SIDE, z / SIDE];
        let Some(p) = map.pages.get(slot(q)).and_then(Option::as_ref) else {
            return 0;
        };
        if tile(p) != q {
            return 0;
        }
        let i = (x % SIDE + SIDE * (z % SIDE)) as usize;
        (p[2 + i / 2] >> (16 * (i % 2))) & 65535
    }

    fn delta(after: &Heights, before: &Heights) -> Vec<(usize, usize)> {
        let mut writes = vec![];
        after.updates(before, |at, w, _| {
            assert!(at >= BASE && at + w.len() <= BASE + WORDS);
            if w.len() == 2 {
                assert_eq!(w, [0, 0]);
            }
            writes.push((at, w.len()));
        });
        writes
    }

    #[test]
    fn pristine_surface_survives_repeat_hits_arrival_after_load_and_new_generation() {
        let mut w = World::new(72, 64, 64, 128, Box::new(Hills(37)));
        let v = TerrainWindow {
            origin: [0; 3],
            dims: [72, 64, 64],
        };
        let empty = Heights::default();
        let mut h = Heights::default();
        h.sync(&w, 0, v, true);
        assert!(!h.active() && delta(&h, &empty).is_empty());
        for y in 29..37 {
            w.queue_edit(Edit::dig(8, y, 24));
        }
        w.flush();
        h.sync(&w, 0, v, true);
        assert_eq!(delta(&h, &empty), [(BASE, PAGE)]);
        assert!(!w.solid(8, 36, 24));
        assert_eq!(lookup(&h, 8, 24), 37);
        assert_eq!(lookup(&h, 9, 24), 38);
        assert_eq!(lookup(&h, 7, 24), 0);
        let old = h.extracted();
        assert!(old.active());
        w.queue_edit(Edit::dig(8, 28, 24));
        w.flush();
        h.sync(&w, 0, v, true);
        assert!(delta(&h, &old).is_empty());
        let mut restored = Heights::default();
        restored.sync(&w, 3, v, true);
        assert_eq!(lookup(&restored, 8, 24), 37);
        // Column 71 itself is the protected outer rim. Dig just inside it.
        w.queue_edit(Edit::dig(69, 37, 48));
        w.flush();
        assert!(!w.solid(69, 37, 48));
        h.sync(&w, 0, v, true);
        assert_eq!(delta(&h, &old), [(BASE + PAGE * slot([2, 1]), PAGE)]);
        assert_eq!(lookup(&old, 71, 48), 0);
        assert_eq!(lookup(&h, 71, 48), 38);
        assert_eq!(lookup(&h, 72, 48), 0);
        let mut other = World::new(72, 64, 64, 128, Box::new(Hills(41)));
        other.queue_edit(Edit::dig(8, 40, 24));
        other.flush();
        let before = h.extracted();
        h.sync(&other, 1, v, true);
        assert_eq!(lookup(&h, 8, 24), 41);
        assert_eq!(lookup(&before, 8, 24), 37);
        assert_eq!(
            delta(&h, &before),
            [(BASE, PAGE), (BASE + PAGE * slot([2, 1]), 2)]
        );
        let last = h.extracted();
        h.sync(&other, 1, v, false);
        assert_eq!(delta(&h, &last), [(BASE, 2)]);

        // A load can spend several frames waiting for the new window.
        let mut gas = crate::gas::GasInput {
            ground_history: last.clone(),
            ..Default::default()
        };
        gas.invalidate_terrain();
        assert!(!gas.ground_history.active());
        assert_eq!(delta(&gas.ground_history, &last), [(BASE, 2)]);
    }

    #[test]
    fn tagged_pages_wrap_without_aliasing_and_resume_a_bounded_cold_load() {
        let mut w = World::new(1376, 32, 32, 64, Box::new(Hills(19)));
        for x in (8..1376).step_by(32) {
            w.queue_edit(Edit::dig(x, 18, 3));
        }
        for _ in 0..43usize.div_ceil(w.max_materialize_per_tick) {
            w.flush();
        }
        assert_eq!(w.touched_chunks(), 43);
        let mut v = TerrainWindow {
            origin: [8, 0, 0],
            dims: [1280, 32, 32],
        };
        let mut h = Heights::default();
        let empty = Heights::default();
        h.sync(&w, 1, v, true);
        assert_eq!(delta(&h, &empty).len(), LOAD_PAGES);
        assert_eq!(lookup(&h, 648, 0), 19);
        let first = h.extracted();
        h.sync(&w, 1, v, true);
        h.sync(&w, 1, v, true);
        assert_eq!(delta(&h, &first).len(), 41 - LOAD_PAGES);
        for x in 8..1288 {
            assert_eq!(lookup(&h, x, 0), 19 + x % 2);
        }
        assert_eq!(lookup(&h, 1320, 0), 0);
        let old = h.extracted();
        v.origin[0] = 40;
        h.sync(&w, 1, v, true);
        assert_eq!(delta(&h, &old), [(BASE, PAGE)]);
        assert_eq!(lookup(&h, 8, 0), 0);
        assert_eq!(lookup(&h, 1319, 0), 20);
        v.origin[0] = 8;
        h.sync(&w, 1, v, true);
        assert_eq!(lookup(&h, 8, 0), 19);
        assert_eq!(lookup(&h, 1319, 0), 0);
    }

    #[test]
    fn deferred_upload_marks_exactly_the_physical_columns_inside_the_shifted_window() {
        let window = TerrainWindow {
            origin: [24, 8, 40],
            dims: [64, 32, 64],
        };
        let mut bits = vec![0u64; 4];
        assert!(!mark_columns(&mut bits, window, [0, 0]));
        assert!(mark_columns(&mut bits, window, [0, 1]));
        assert!(mark_columns(&mut bits, window, [1, 2]));
        assert!(mark_columns(&mut bits, window, [2, 3]));
        for i in 0..256 {
            let x = (i % 8 + 5) % 8 + 3;
            let z = (i / 32 + 3) % 8 + 5;
            let want = (i / 8) % 4 == 0 && matches!([x / 4, z / 4], [0, 1] | [1, 2] | [2, 3]);
            assert_eq!(
                bits[i / 64] & (1u64 << (i % 64)) != 0,
                want,
                "{i} -> {x} {z}"
            );
        }
    }

    #[test]
    fn high_cut_exposes_only_the_visible_depth_below_the_window_ceiling() {
        let wgsl = include_str!("../terrain_relief.wgsl");
        assert!(wgsl.contains("let ceiling=min(original,y_ceil);"));
        assert!(wgsl.contains("if top<ceiling {loss=ceiling-top;}"));
        let visible = |base: u32, top: u32, end| base.min(end).saturating_sub(top);
        assert_eq!(visible(70, 64, 64), 0);
        assert_eq!(visible(70, 50, 64), 14);
        assert_eq!(visible(64, 50, 64), 14);
        assert_eq!(visible(70, 50, 96), 20);
        assert_eq!(visible(48, 50, 64), 0);
    }

    #[test]
    fn through_cut_can_dust_a_lip_without_creating_a_floor_or_support() {
        let relief = include_str!("../terrain_relief.wgsl");
        let draw = include_str!("../gas_draw.wgsl");
        assert!(relief.contains("if original>max(wy,top) && original<=y_ceil"));
        assert!(relief.contains("word=min(original-wy,2047u)<<21u;"));
        assert!(draw.contains("select(f32(col&65535u),p.terrain_origin.y,through)"));
        assert!(draw.contains("covered+=select(scar,w,through)"));
        assert!(draw.contains("nearby+=scar*"));
        let clipped = |original: u32, top: u32, shallow_soil: bool| {
            let wy = 64;
            if (top <= wy || (shallow_soil && top <= wy + 3))
                && original > top.max(wy)
                && original <= wy + 192
            {
                (original - wy) << 21
            } else {
                0
            }
        };
        let span = clipped(72, 58, false);
        assert_eq!(span & 0x1f_ffff, 0); // no height, material or fitted-floor scar
        assert_eq!(span >> 21, 8);
        let gap = |y: i32| (64 - y).max(y - 64 - (span >> 21) as i32).max(0);
        assert_eq!((gap(68), gap(72), gap(86)), (0, 0, 14));
        assert_eq!(clipped(72, 66, true), span);
        assert_eq!(clipped(72, 66, false), 0); // non-soil roof
        assert_eq!(clipped(66, 66, true), 0); // intact slope
        assert_eq!(clipped(64, 58, false), 0); // cut entirely below
        assert_eq!(clipped(257, 58, false), 0); // actual roof unknown
        assert_eq!(clipped(0, 58, false), 0); // absent reference
    }

    #[test]
    fn repacking_a_cut_never_lifts_the_fit_or_flattens_a_slope() {
        let relief = include_str!("../terrain_relief.wgsl");
        let surface = include_str!("../terrain_surface.wgsl");
        assert!(relief.contains("let centre=bricks[RAW_HEIGHT+id]&0x1fffffu;"));
        assert!(relief.contains("select(0u,centre|encoded|select(0u,0x80000000u,flat_tile),valid)"));
        assert!(surface.contains("i32((code>>21u)&1023u)-512"));
        // The crater floor can be planar while its neighbouring column
        // has a different removed thickness. Exercise all eleven raw bits.
        for loss in 0..=2047u32 {
            let surface_word = 249 | (7 << 16) | (u32::from(loss != 0) << 20);
            let raw = surface_word | (loss << 21);
            for offset in [-371i32, -128, -1, 0, 1, 128, 371, 486] {
                for flat in [false, true] {
                    let encoded = ((offset + 512) as u32) << 21;
                    let fit = (raw & 0x1f_ffff) | encoded | (u32::from(flat) << 31);
                    assert_eq!(fit & 0x1f_ffff, surface_word);
                    assert_eq!(((fit >> 21) & 1023) as i32 - 512, offset);
                    assert_eq!(fit >> 31 != 0, flat);
                }
            }
        }
    }

    #[test]
    fn reference_and_relief_use_disjoint_bits_and_preserve_the_old_lip() {
        let wgsl = include_str!("../terrain_relief.wgsl");
        let draw = include_str!("../gas_draw.wgsl");
        assert_eq!((BASE, STRIDE, PAGE, SIDE), (6_459_779, 41, 514, 32));
        assert!(wgsl.contains("let slot=vec2<u32>(tile)%vec2(41u);"));
        assert!(wgsl.contains("6459779u+514u*(slot.x+41u*slot.y)"));
        assert!(wgsl.contains("if base+514u>arrayLength(&bricks)"));
        assert!(wgsl.contains("if original!=0u"));
        assert!(wgsl.contains("min(loss,2047u)<<21u"));
        assert!(draw.contains("let gap=max(-dy,dy-f32(col>>21u))"));
        let test = |top: u32, original: u32, receiver: i32| {
            let loss = original.saturating_sub(top).min(2047);
            let word = top | (14 << 16) | (u32::from(loss > 0) << 20) | (loss << 21);
            assert_eq!((word >> 16) & 15, 14);
            assert_eq!(word & 65535, top);
            let y = receiver - top as i32;
            ((word >> 20) & 1, (-y).max(y - (word >> 21) as i32).max(0))
        };
        assert_eq!(test(249, 272, 249), (1, 0));
        assert_eq!(test(249, 272, 272), (1, 0));
        assert_eq!(test(249, 272, 286), (1, 14));
        assert_eq!(test(249, 272, 232), (1, 17));
        assert_eq!(test(272, 272, 272), (0, 0));
        assert_eq!(test(275, 272, 275), (0, 0));
        assert_eq!(test(249, 65000, 2296), (1, 0));
    }
}
