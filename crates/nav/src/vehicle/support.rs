//! Source evidence for event-driven, stable-only sole contacts.
use super::{Changed, Probe, Rubble};
use fx::Fx;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
    sync::Arc,
};

pub const STRUCTURE_KIND: u8 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SupportRef {
    /// 0 = terrain, 1 = small fragment, 2 = authored static column overlay,
    /// 3 = large structure (wrecked hull/building, detached section, world body).
    /// Live debris always supplies the complete fragment catalogue.
    pub kind: u8,
    pub id: u64,
    pub content: u64,
    pub pose: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Validity {
    Supported,
    Moving,
    Unsupported,
    Removed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub height: Fx,
    pub source: SupportRef,
    pub validity: Validity,
}
pub trait Surface {
    fn sample(&self, x: Fx, y: Fx, z: Fx) -> Sample;
    fn validity(&self, source: SupportRef) -> Validity;
}
pub fn mix(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(0x100000001b3)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub source: SupportRef,
    pub position: [Fx; 3],
    pub basis: [[Fx; 3]; 3],
    pub low: [Fx; 3],
    pub high: [Fx; 3],
    pub shape: u64,
    pub centre: [Fx; 3],
    pub side: u8,
    pub mm: u16,
    pub stable: bool,
    pub moving: bool,
}
#[inline]
fn floor_fx_i32(v: Fx) -> i32 {
    (v.raw() >> 32) as i32
}

#[inline]
fn ceil_fx(v: Fx) -> Fx {
    Fx::from_int(floor_fx_i32(v).saturating_add(i32::from((v.raw() & 0xffff_ffff) != 0)))
}

impl Piece {
    /// top() never returns above its ray start. Keep negative/invalid bounds
    /// on the full path; positive rounding has a monotone integer upper bound.
    fn rounded_upper(&self) -> Option<Fx> {
        let start = self.high[1].add(Fx::from_ratio(1, 1000));
        if start <= Fx::ZERO || self.low[1] > self.high[1] {
            return None;
        }
        floor_fx_i32(start)
            .checked_add(i32::from((start.raw() & 0xffff_ffff) != 0))
            .map(Fx::from_int)
    }
    #[inline]
    pub fn pages(&self) -> ([i32; 2], [i32; 2]) {
        (
            [0, 2].map(|a| floor_fx_i32(self.low[a]).div_euclid(super::PAGE_SIDE as i32)),
            [0, 2].map(|a| floor_fx_i32(self.high[a]).div_euclid(super::PAGE_SIDE as i32)),
        )
    }
    /// Non-empty page bounds for `StaticPage` storage; equals `pages()` for all valid pieces.
    #[inline]
    pub fn page_bounds(&self) -> ([i32; 2], [i32; 2]) {
        let (lo, hi) = self.pages();
        (lo, [hi[0].max(lo[0]), hi[1].max(lo[1])])
    }
    /// A vertical ray crosses at most 6*side cell-face planes. Test occupied
    /// intervals, not every cell in the piece or every voxel in the world.
    fn top(&self, x: Fx, z: Fx) -> Option<Fx> {
        if self.mm == 0 || !(1..=4).contains(&self.side) {
            return None;
        }
        if x < self.low[0] || x > self.high[0] || z < self.low[2] || z > self.high[2] {
            return None;
        }
        let eps = Fx::from_ratio(1, 1000);
        let start = self.high[1].add(eps);
        let span = start.sub(self.low[1]).add(eps);
        let scale = Fx::from_ratio(i32::from(self.mm), i32::from(voxel::unit::WORLD_MM));
        let d = [
            x.sub(self.position[0]),
            start.sub(self.position[1]),
            z.sub(self.position[2]),
        ];
        let q = std::array::from_fn::<_, 3, _>(|i| {
            (0..3)
                .fold(Fx::ZERO, |v, a| v.add(d[a].mul(self.basis[i][a])))
                .div(scale)
                .add(self.centre[i])
        });
        let direction = self.basis.map(|b| b[1].neg().div(scale));
        let half = Fx::from_ratio(49, 100); // Same occupied cell skin as Fragment::bounds.
        let mut planes = [Fx::ZERO; 26];
        planes[1] = span;
        let mut count = 2;
        for axis in 0..3 {
            if direction[axis] == Fx::ZERO {
                continue;
            }
            for cell in 0..self.side {
                for edge in [half.neg(), half] {
                    let t = Fx::from_int(i32::from(cell))
                        .add(edge)
                        .sub(q[axis])
                        .div(direction[axis]);
                    if t > Fx::ZERO && t < span {
                        planes[count] = t;
                        count += 1;
                    }
                }
            }
        }
        planes[..count].sort_unstable();
        for window in planes[..count].windows(2) {
            if window[0] == window[1] {
                continue;
            }
            let t = window[0].add(window[1]).mul(Fx::from_ratio(1, 2));
            let point = std::array::from_fn::<_, 3, _>(|a| q[a].add(direction[a].mul(t)));
            let cell = point.map(|p| (p.add(Fx::from_ratio(1, 2)).raw() >> 32) as i32);
            let side = i32::from(self.side);
            if cell.iter().any(|&c| c < 0 || c >= side) {
                continue;
            }
            if (0..3).any(|a| point[a].sub(Fx::from_int(cell[a])).abs() > half) {
                continue;
            }
            let bit = (cell[0] + side * cell[1] + side * side * cell[2]) as u32;
            if self.shape & (1u64 << bit) != 0 {
                return Some(start.sub(window[0]));
            }
        }
        None
    }
}

const ID_SHARDS: usize = 64;
type StaticIdShard = Vec<(u64, u64, bool)>;

#[derive(Clone, Debug, Default)]
pub struct StaticPage {
    pieces: Vec<Piece>,
    fine: std::sync::OnceLock<RayBins>,
}
impl StaticPage {
    #[cfg(test)]
    pub fn has_ray_bins(&self) -> bool {
        self.fine.get().is_some()
    }
}

#[derive(Clone, Debug, Default)]
struct QueryPage {
    pieces: Vec<usize>,
    fine: std::sync::OnceLock<RayBins>,
}

/// A probe borrows one immutable catalogue. Cache only page ownership, never
/// a ray, contact, revision or readiness result. References cannot outlive it.
#[derive(Default)]
pub(super) struct PageCursor<'a> {
    source: Option<&'a Sources>,
    key: [i32; 2],
    dynamic_page: Option<&'a QueryPage>,
    static_page: Option<&'a StaticPage>,
    dynamic_bound: bool,
    static_bound: bool,
}

#[derive(Clone, Debug, Default)]
struct RayBins {
    starts: Vec<usize>,
    indices: Vec<usize>,
    wide: Vec<usize>,
}

fn build_ray_bins_direct(pieces: &[Piece], key: [i32; 2]) -> RayBins {
    let side = super::PAGE_SIDE as i32;
    let cells = (side * side) as usize;
    let origin = key.map(|p| p * side);
    let mut ranges = Vec::new();
    let mut wide = Vec::new();
    for (i, p) in pieces.iter().enumerate() {
        let lo = [0, 2].map(|a| (p.low[a].raw() >> 32) as i32);
        let hi = [0, 2].map(|a| (p.high[a].raw() >> 32) as i32);
        if lo[0] > hi[0] || lo[1] > hi[1] {
            continue;
        }
        let w = i64::from(hi[0]) - i64::from(lo[0]) + 1;
        let h = i64::from(hi[1]) - i64::from(lo[1]) + 1;
        // Bound duplication before multiplication or cell enumeration.
        if w > 64 || h > 64 || w * h > 64 {
            wide.push(i);
            continue;
        }
        let local =
            |v: i32, a: usize| (i64::from(v) - i64::from(origin[a])).clamp(0, i64::from(side - 1)) as i32;
        ranges.push((i, [local(lo[0], 0), local(lo[1], 1)], [local(hi[0], 0), local(hi[1], 1)]));
    }
    if ranges.is_empty() {
        return RayBins {
            wide,
            ..Default::default()
        };
    }
    let mut starts = vec![0; cells + 1];
    for &(_, lo, hi) in &ranges {
        for z in lo[1]..=hi[1] {
            for x in lo[0]..=hi[0] {
                starts[(x + side * z) as usize + 1] += 1;
            }
        }
    }
    for i in 0..cells {
        starts[i + 1] += starts[i];
    }
    let mut indices = vec![0; starts[cells]];
    let mut next = starts[..cells].to_vec();
    // Page pieces already follow catalogue order. Each row keeps it.
    for (i, lo, hi) in ranges {
        for z in lo[1]..=hi[1] {
            for x in lo[0]..=hi[0] {
                let cell = (x + side * z) as usize;
                indices[next[cell]] = i;
                next[cell] += 1;
            }
        }
    }
    RayBins {
        starts,
        indices,
        wide,
    }
}

fn build_ray_bins_indexed(pieces: &[Piece], page_indices: &[usize], key: [i32; 2]) -> RayBins {
    let side = super::PAGE_SIDE as i32;
    let cells = (side * side) as usize;
    let origin = key.map(|p| p * side);
    let mut ranges = Vec::new();
    let mut wide = Vec::new();
    for &i in page_indices {
        let p = &pieces[i];
        let lo = [0, 2].map(|a| (p.low[a].raw() >> 32) as i32);
        let hi = [0, 2].map(|a| (p.high[a].raw() >> 32) as i32);
        if lo[0] > hi[0] || lo[1] > hi[1] {
            continue;
        }
        let w = i64::from(hi[0]) - i64::from(lo[0]) + 1;
        let h = i64::from(hi[1]) - i64::from(lo[1]) + 1;
        if w > 64 || h > 64 || w * h > 64 {
            wide.push(i);
            continue;
        }
        let local =
            |v: i32, a: usize| (i64::from(v) - i64::from(origin[a])).clamp(0, i64::from(side - 1)) as i32;
        ranges.push((i, [local(lo[0], 0), local(lo[1], 1)], [local(hi[0], 0), local(hi[1], 1)]));
    }
    if ranges.is_empty() {
        return RayBins {
            wide,
            ..Default::default()
        };
    }
    let mut starts = vec![0; cells + 1];
    for &(_, lo, hi) in &ranges {
        for z in lo[1]..=hi[1] {
            for x in lo[0]..=hi[0] {
                starts[(x + side * z) as usize + 1] += 1;
            }
        }
    }
    for i in 0..cells {
        starts[i + 1] += starts[i];
    }
    let mut indices = vec![0; starts[cells]];
    let mut next = starts[..cells].to_vec();
    for (i, lo, hi) in ranges {
        for z in lo[1]..=hi[1] {
            for x in lo[0]..=hi[0] {
                let cell = (x + side * z) as usize;
                indices[next[cell]] = i;
                next[cell] += 1;
            }
        }
    }
    RayBins {
        starts,
        indices,
        wide,
    }
}

fn save_piece(b: &mut fx::blob::Blob, p: &Piece) {
    b.u8(p.source.kind);
    b.u64(p.source.id);
    b.u64(p.source.content);
    b.u64(p.source.pose);
    for v in p.position {
        b.fx(v);
    }
    for axis in p.basis {
        for v in axis {
            b.fx(v);
        }
    }
    for v in p.low {
        b.fx(v);
    }
    for v in p.high {
        b.fx(v);
    }
    b.u64(p.shape);
    for v in p.centre {
        b.fx(v);
    }
    b.u8(p.side);
    b.u16(p.mm);
    b.bool(p.stable);
    b.bool(p.moving);
}

#[derive(Clone, Debug)]
pub struct Sources {
    catalogued: bool,
    generation: u64,
    static_count: usize,
    static_pages: BTreeMap<[i32; 2], Arc<StaticPage>>,
    static_ids: [Option<Arc<StaticIdShard>>; ID_SHARDS],
    dynamic: Vec<Piece>,
    dynamic_pages: std::sync::OnceLock<BTreeMap<[i32; 2], QueryPage>>,
}
impl Default for Sources {
    fn default() -> Self {
        Self {
            catalogued: false,
            generation: 0,
            static_count: 0,
            static_pages: BTreeMap::new(),
            static_ids: [const { None }; ID_SHARDS],
            dynamic: Vec::new(),
            dynamic_pages: std::sync::OnceLock::new(),
        }
    }
}
impl PartialEq for Sources {
    fn eq(&self, other: &Self) -> bool {
        self.catalogued == other.catalogued
            && self.static_count == other.static_count
            && self.dynamic == other.dynamic
            && self.static_pages.len() == other.static_pages.len()
            && self
                .static_pages
                .iter()
                .zip(other.static_pages.iter())
                .all(|((ka, pa), (kb, pb))| {
                    ka == kb && (Arc::ptr_eq(pa, pb) || pa.pieces == pb.pieces)
                })
    }
}
impl Eq for Sources {}

impl Sources {
    pub fn new(mut pieces: Vec<Piece>) -> Self {
        if !pieces.windows(2).all(|w| w[0].source.id <= w[1].source.id) {
            pieces.sort_unstable_by_key(|p| p.source.id);
        }
        let mut static_pieces = Vec::new();
        let mut dynamic = Vec::new();
        for p in pieces {
            if p.stable {
                static_pieces.push(p);
            } else {
                dynamic.push(p);
            }
        }
        Self::from_partitioned(0, static_pieces, dynamic)
    }

    pub fn from_partitioned(
        generation: u64,
        mut static_pieces: Vec<Piece>,
        mut dynamic: Vec<Piece>,
    ) -> Self {
        if !static_pieces
            .windows(2)
            .all(|w| w[0].source.id <= w[1].source.id)
        {
            static_pieces.sort_unstable_by_key(|p| p.source.id);
        }
        if !dynamic
            .windows(2)
            .all(|w| w[0].source.id <= w[1].source.id)
        {
            dynamic.sort_unstable_by_key(|p| p.source.id);
        }
        let static_count = static_pieces.len();
        let mut page_builders: BTreeMap<[i32; 2], Vec<Piece>> = BTreeMap::new();
        let mut id_builders: [Vec<(u64, u64, bool)>; ID_SHARDS] =
            std::array::from_fn(|_| Vec::new());
        for p in static_pieces {
            let shard = (p.source.id as usize) & (ID_SHARDS - 1);
            id_builders[shard].push((p.source.id, p.source.pose, p.moving));
            let (lo, hi) = p.page_bounds();
            if lo == hi {
                page_builders.entry(lo).or_default().push(p);
            } else {
                for x in lo[0]..=hi[0] {
                    for z in lo[1]..=hi[1] {
                        page_builders.entry([x, z]).or_default().push(p.clone());
                    }
                }
            }
        }
        let static_pages = page_builders
            .into_iter()
            .map(|(k, pieces)| {
                (
                    k,
                    Arc::new(StaticPage {
                        pieces,
                        fine: std::sync::OnceLock::new(),
                    }),
                )
            })
            .collect();
        let static_ids = std::array::from_fn(|s| {
            if id_builders[s].is_empty() {
                None
            } else {
                Some(Arc::new(std::mem::take(&mut id_builders[s])))
            }
        });
        Self {
            catalogued: true,
            generation,
            static_count,
            static_pages,
            static_ids,
            dynamic,
            dynamic_pages: std::sync::OnceLock::new(),
        }
    }

    /// Incrementally update `static_pages` and `static_ids` via Arc copy-on-write,
    /// keeping all untouched `Arc<StaticPage>`s and their `OnceLock<RayBins>` intact.
    pub fn update_incremental(
        &self,
        generation: u64,
        removed_static: &[(u64, [i32; 2], [i32; 2])],
        mut upserted_static: Vec<Piece>,
        mut dynamic: Vec<Piece>,
    ) -> Self {
        debug_assert!(self.catalogued);
        if !upserted_static
            .windows(2)
            .all(|w| w[0].source.id <= w[1].source.id)
        {
            upserted_static.sort_unstable_by_key(|p| p.source.id);
        }
        if !dynamic
            .windows(2)
            .all(|w| w[0].source.id <= w[1].source.id)
        {
            dynamic.sort_unstable_by_key(|p| p.source.id);
        }
        if removed_static.is_empty() && upserted_static.is_empty() {
            return Self {
                catalogued: true,
                generation,
                static_count: self.static_count,
                static_pages: self.static_pages.clone(),
                static_ids: self.static_ids.clone(),
                dynamic,
                dynamic_pages: std::sync::OnceLock::new(),
            };
        }
        let mut static_pages = self.static_pages.clone();
        let mut static_ids = self.static_ids.clone();

        let mut page_rem: BTreeMap<[i32; 2], Vec<u64>> = BTreeMap::new();
        let mut shard_rem: [Vec<u64>; ID_SHARDS] = std::array::from_fn(|_| Vec::new());
        for &(id, lo, hi) in removed_static {
            shard_rem[(id as usize) & (ID_SHARDS - 1)].push(id);
            let hi = [hi[0].max(lo[0]), hi[1].max(lo[1])];
            for x in lo[0]..=hi[0] {
                for z in lo[1]..=hi[1] {
                    page_rem.entry([x, z]).or_default().push(id);
                }
            }
        }
        for (key, mut rem_ids) in page_rem {
            rem_ids.sort_unstable();
            rem_ids.dedup();
            if let Some(arc_page) = static_pages.get_mut(&key) {
                let page = Arc::make_mut(arc_page);
                page.fine = std::sync::OnceLock::new();
                page.pieces
                    .retain(|p| rem_ids.binary_search(&p.source.id).is_err());
                if page.pieces.is_empty() {
                    static_pages.remove(&key);
                }
            }
        }

        let mut page_add: BTreeMap<[i32; 2], Vec<Piece>> = BTreeMap::new();
        let mut shard_add: [Vec<(u64, u64, bool)>; ID_SHARDS] =
            std::array::from_fn(|_| Vec::new());
        for p in upserted_static.iter() {
            shard_add[(p.source.id as usize) & (ID_SHARDS - 1)].push((
                p.source.id,
                p.source.pose,
                p.moving,
            ));
            let (lo, hi) = p.page_bounds();
            for x in lo[0]..=hi[0] {
                for z in lo[1]..=hi[1] {
                    page_add.entry([x, z]).or_default().push(p.clone());
                }
            }
        }
        for (key, added) in page_add {
            let arc_page = static_pages
                .entry(key)
                .or_insert_with(|| Arc::new(StaticPage::default()));
            let page = Arc::make_mut(arc_page);
            page.fine = std::sync::OnceLock::new();
            if page.pieces.is_empty()
                || page.pieces.last().unwrap().source.id <= added[0].source.id
            {
                page.pieces.extend(added);
            } else {
                let old = std::mem::take(&mut page.pieces);
                page.pieces.reserve(old.len() + added.len());
                let mut ia = old.into_iter().peekable();
                let mut ib = added.into_iter().peekable();
                loop {
                    match (ia.peek(), ib.peek()) {
                        (Some(a), Some(b)) if a.source.id <= b.source.id => {
                            page.pieces.push(ia.next().unwrap());
                        }
                        (Some(_), Some(_)) | (None, Some(_)) => {
                            page.pieces.push(ib.next().unwrap());
                        }
                        (Some(_), None) => {
                            page.pieces.push(ia.next().unwrap());
                        }
                        (None, None) => break,
                    }
                }
            }
        }

        for s in 0..ID_SHARDS {
            if shard_rem[s].is_empty() && shard_add[s].is_empty() {
                continue;
            }
            let mut rem = std::mem::take(&mut shard_rem[s]);
            rem.sort_unstable();
            rem.dedup();
            let add = std::mem::take(&mut shard_add[s]);
            let mut current = static_ids[s]
                .as_mut()
                .map(|arc| std::mem::take(Arc::make_mut(arc)))
                .unwrap_or_default();
            if !rem.is_empty() {
                current.retain(|&(id, _, _)| rem.binary_search(&id).is_err());
            }
            if !add.is_empty() {
                if current.is_empty() || current.last().unwrap().0 <= add[0].0 {
                    current.extend(add);
                } else {
                    let old = std::mem::take(&mut current);
                    current.reserve(old.len() + add.len());
                    let mut ia = old.into_iter().peekable();
                    let mut ib = add.into_iter().peekable();
                    loop {
                        match (ia.peek(), ib.peek()) {
                            (Some(a), Some(b)) if a.0 <= b.0 => current.push(ia.next().unwrap()),
                            (Some(_), Some(_)) | (None, Some(_)) => current.push(ib.next().unwrap()),
                            (Some(_), None) => current.push(ia.next().unwrap()),
                            (None, None) => break,
                        }
                    }
                }
            }
            static_ids[s] = if current.is_empty() {
                None
            } else {
                Some(Arc::new(current))
            };
        }

        let static_count = self
            .static_count
            .checked_sub(removed_static.len())
            .expect("removed static count")
            + upserted_static.len();
        Self {
            catalogued: true,
            generation,
            static_count,
            static_pages,
            static_ids,
            dynamic,
            dynamic_pages: std::sync::OnceLock::new(),
        }
    }

    #[inline]
    pub fn is_catalogued(&self) -> bool {
        self.catalogued
    }
    #[inline]
    pub fn generation(&self) -> u64 {
        self.generation
    }
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.static_count == 0 && self.dynamic.is_empty()
    }
    #[cfg(test)]
    pub fn static_pages_map(&self) -> &BTreeMap<[i32; 2], Arc<StaticPage>> {
        &self.static_pages
    }

    fn ordered_static_iter(&self) -> impl Iterator<Item = &Piece> + '_ {
        let mut heap: BinaryHeap<Reverse<(u64, [i32; 2], usize)>> = BinaryHeap::new();
        let next_owned = |key: [i32; 2], pieces: &[Piece], mut idx: usize| -> Option<usize> {
            while idx < pieces.len() {
                if pieces[idx].page_bounds().0 == key {
                    return Some(idx);
                }
                idx += 1;
            }
            None
        };
        for (&key, page) in &self.static_pages {
            if let Some(first) = next_owned(key, &page.pieces, 0) {
                heap.push(Reverse((page.pieces[first].source.id, key, first)));
            }
        }
        std::iter::from_fn(move || {
            let Reverse((_, key, idx)) = heap.pop()?;
            let page = &self.static_pages[&key];
            let piece = &page.pieces[idx];
            if let Some(next_idx) = next_owned(key, &page.pieces, idx + 1) {
                heap.push(Reverse((page.pieces[next_idx].source.id, key, next_idx)));
            }
            Some(piece)
        })
    }

    fn ordered_all_iter(&self) -> impl Iterator<Item = &Piece> + '_ {
        let mut stat = self.ordered_static_iter().peekable();
        let mut dyn_it = self.dynamic.iter().peekable();
        std::iter::from_fn(move || match (stat.peek(), dyn_it.peek()) {
            (Some(a), Some(b)) if a.source.id <= b.source.id => stat.next(),
            (Some(_), Some(_)) | (None, Some(_)) => dyn_it.next(),
            (Some(_), None) => stat.next(),
            (None, None) => None,
        })
    }

    /// The previous support phase is semantic state: a cold catalogue must
    /// not look like a birth/change of every carrier after restoring a save.
    /// Only piece metadata is stored; occupied cubes are never enumerated.
    pub fn save_baseline(&self, b: &mut fx::blob::Blob) {
        b.bool(self.catalogued);
        b.u32((self.static_count + self.dynamic.len()) as u32);
        let mut written = 0usize;
        for p in self.ordered_all_iter() {
            save_piece(b, p);
            written += 1;
        }
        debug_assert_eq!(written, self.static_count + self.dynamic.len());
    }

    pub fn load_baseline(s: &mut fx::blob::Scan) -> Option<Self> {
        let catalogued = s.bool();
        let count = s.u32() as usize;
        if count > 1 << 20 || count > s.left() / 206 || !catalogued && count != 0 {
            return None;
        }
        if !catalogued {
            return s.ok().then(Self::default);
        }
        let mut static_pieces = Vec::new();
        let mut dynamic = Vec::new();
        let mut last = None;
        for _ in 0..count {
            let source = SupportRef {
                kind: s.u8(),
                id: s.u64(),
                content: s.u64(),
                pose: s.u64(),
            };
            let position = std::array::from_fn(|_| s.fx());
            let basis = std::array::from_fn(|_| std::array::from_fn(|_| s.fx()));
            let low = std::array::from_fn(|_| s.fx());
            let high = std::array::from_fn(|_| s.fx());
            let shape = s.u64();
            let centre = std::array::from_fn(|_| s.fx());
            let side = s.u8();
            let mm = s.u16();
            let stable = s.bool();
            let moving = s.bool();
            let bounded =
                |v: Fx| v.raw().unsigned_abs() <= Fx::from_int(Fx::MAX_SAFE_COORD).raw() as u64;
            if !(1..=2).contains(&source.kind)
                || last.is_some_and(|id| id >= source.id)
                || !(1..=4).contains(&side)
                || mm == 0
                || shape == 0
                || side < 4 && shape >> (u32::from(side).pow(3)) != 0
                || position
                    .into_iter()
                    .chain(low)
                    .chain(high)
                    .chain(centre)
                    .any(|v| !bounded(v))
                || (0..3).any(|a| low[a] > high[a])
                || basis
                    .iter()
                    .flatten()
                    .any(|v| v.raw().unsigned_abs() > Fx::from_int(2).raw() as u64)
                || !s.ok()
            {
                return None;
            }
            last = Some(source.id);
            let piece = Piece {
                source,
                position,
                basis,
                low,
                high,
                shape,
                centre,
                side,
                mm,
                stable,
                moving,
            };
            if stable {
                static_pieces.push(piece);
            } else {
                dynamic.push(piece);
            }
        }
        s.ok()
            .then(|| Self::from_partitioned(0, static_pieces, dynamic))
    }

    pub fn changes(&self, next: &Self, dirty: &mut Changed) {
        // No piece can change when both catalogues are empty. Legacy column
        // fallback changes are marked locally by Rubble::mark_support_changes.
        if self.catalogued != next.catalogued && !(self.is_empty() && next.is_empty()) {
            dirty.all = true;
        }
        let mark = |p: &Piece, dirty: &mut Changed| {
            let (lo, hi) = p.pages();
            for x in lo[0]..=hi[0] {
                for z in lo[1]..=hi[1] {
                    dirty.pages.insert([x, z]);
                }
            }
        };
        let (mut a, mut b) = (0, 0);
        while a < self.dynamic.len() || b < next.dynamic.len() {
            match (self.dynamic.get(a), next.dynamic.get(b)) {
                (Some(old), Some(new)) if old.source.id == new.source.id => {
                    if old != new {
                        mark(old, dirty);
                        mark(new, dirty);
                    }
                    a += 1;
                    b += 1;
                }
                (Some(old), Some(new)) if old.source.id < new.source.id => {
                    mark(old, dirty);
                    a += 1;
                }
                (Some(_), Some(new)) => {
                    mark(new, dirty);
                    b += 1;
                }
                (Some(old), None) => {
                    mark(old, dirty);
                    a += 1;
                }
                (None, Some(new)) => {
                    mark(new, dirty);
                    b += 1;
                }
                _ => break,
            }
        }

        let mut it_a = self.static_pages.iter().peekable();
        let mut it_b = next.static_pages.iter().peekable();
        loop {
            match (it_a.peek(), it_b.peek()) {
                (Some(&(ka, pa)), Some(&(kb, pb))) if ka == kb => {
                    if !Arc::ptr_eq(pa, pb) {
                        let (mut ia, mut ib) = (0, 0);
                        while ia < pa.pieces.len() || ib < pb.pieces.len() {
                            match (pa.pieces.get(ia), pb.pieces.get(ib)) {
                                (Some(old), Some(new)) if old.source.id == new.source.id => {
                                    if old != new {
                                        mark(old, dirty);
                                        mark(new, dirty);
                                    }
                                    ia += 1;
                                    ib += 1;
                                }
                                (Some(old), Some(new)) if old.source.id < new.source.id => {
                                    mark(old, dirty);
                                    ia += 1;
                                }
                                (Some(_), Some(new)) => {
                                    mark(new, dirty);
                                    ib += 1;
                                }
                                (Some(old), None) => {
                                    mark(old, dirty);
                                    ia += 1;
                                }
                                (None, Some(new)) => {
                                    mark(new, dirty);
                                    ib += 1;
                                }
                                _ => break,
                            }
                        }
                    }
                    it_a.next();
                    it_b.next();
                }
                (Some(&(ka, pa)), Some(&(kb, _))) if ka < kb => {
                    for old in &pa.pieces {
                        mark(old, dirty);
                    }
                    it_a.next();
                }
                (Some(_), Some(&(_, pb))) => {
                    for new in &pb.pieces {
                        mark(new, dirty);
                    }
                    it_b.next();
                }
                (Some(&(_, pa)), None) => {
                    for old in &pa.pieces {
                        mark(old, dirty);
                    }
                    it_a.next();
                }
                (None, Some(&(_, pb))) => {
                    for new in &pb.pieces {
                        mark(new, dirty);
                    }
                    it_b.next();
                }
                (None, None) => break,
            }
        }
    }

    pub(crate) fn validity(&self, source: SupportRef) -> Validity {
        if source.kind == 0 {
            return Validity::Supported;
        }
        if let Ok(i) = self.dynamic.binary_search_by_key(&source.id, |p| p.source.id) {
            let p = &self.dynamic[i];
            return if p.moving || p.source.pose != source.pose {
                Validity::Moving
            } else {
                Validity::Unsupported
            };
        }
        if let Some(shard) = &self.static_ids[(source.id as usize) & (ID_SHARDS - 1)] {
            if let Ok(i) = shard.binary_search_by_key(&source.id, |&(id, _, _)| id) {
                let (_, pose, moving) = shard[i];
                return if moving || pose != source.pose {
                    Validity::Moving
                } else {
                    Validity::Supported
                };
            }
        }
        Validity::Removed
    }

    fn query_dynamic_pages(&self) -> &BTreeMap<[i32; 2], QueryPage> {
        let side = super::PAGE_SIDE as i32;
        self.dynamic_pages.get_or_init(|| {
            let mut pages: BTreeMap<[i32; 2], QueryPage> = BTreeMap::new();
            for (i, p) in self.dynamic.iter().enumerate() {
                let lo = [0, 2].map(|a| ((p.low[a].raw() >> 32) as i32).div_euclid(side));
                let hi = [0, 2].map(|a| ((p.high[a].raw() >> 32) as i32).div_euclid(side));
                for x in lo[0]..=hi[0] {
                    for z in lo[1]..=hi[1] {
                        pages.entry([x, z]).or_default().pieces.push(i);
                    }
                }
            }
            pages
        })
    }

    #[inline]
    fn ensure_cursor<'a>(&'a self, key: [i32; 2], cursor: &mut PageCursor<'a>) {
        if cursor.key != key || !cursor.source.is_some_and(|s| std::ptr::eq(s, self)) {
            *cursor = PageCursor {
                source: Some(self),
                key,
                dynamic_page: None,
                static_page: None,
                dynamic_bound: false,
                static_bound: false,
            };
        }
    }

    fn dynamic_at_cached<'a>(
        &'a self,
        x: Fx,
        z: Fx,
        cursor: &mut PageCursor<'a>,
    ) -> impl Iterator<Item = &'a Piece> + 'a {
        if self.dynamic.is_empty() {
            return self.at_dynamic_page([0; 2], [0; 2], None);
        }
        let side = super::PAGE_SIDE as i32;
        let cell = [x, z].map(|p| (p.raw() >> 32) as i32);
        let key = cell.map(|p| p.div_euclid(side));
        self.ensure_cursor(key, cursor);
        let page = if cursor.dynamic_bound {
            cursor.dynamic_page
        } else {
            let p = self.query_dynamic_pages().get(&key);
            cursor.dynamic_page = p;
            cursor.dynamic_bound = true;
            p
        };
        self.at_dynamic_page(key, cell, page)
    }

    fn static_at_cached<'a>(
        &'a self,
        x: Fx,
        z: Fx,
        cursor: &mut PageCursor<'a>,
    ) -> impl Iterator<Item = &'a Piece> + 'a {
        if self.static_pages.is_empty() {
            return self.at_static_page([0; 2], [0; 2], None);
        }
        let side = super::PAGE_SIDE as i32;
        let cell = [x, z].map(|p| (p.raw() >> 32) as i32);
        let key = cell.map(|p| p.div_euclid(side));
        self.ensure_cursor(key, cursor);
        let page = if cursor.static_bound {
            cursor.static_page
        } else {
            let p = self.static_pages.get(&key).map(Arc::as_ref);
            cursor.static_page = p;
            cursor.static_bound = true;
            p
        };
        self.at_static_page(key, cell, page)
    }

    fn at_dynamic_page<'a>(
        &'a self,
        key: [i32; 2],
        cell: [i32; 2],
        page: Option<&'a QueryPage>,
    ) -> impl Iterator<Item = &'a Piece> + 'a {
        let side = super::PAGE_SIDE as i32;
        let (row, wide): (&[usize], &[usize]) = if let Some(page) = page {
            if page.pieces.len() <= 32 {
                (page.pieces.as_slice(), &[])
            } else {
                let bins = page
                    .fine
                    .get_or_init(|| build_ray_bins_indexed(&self.dynamic, &page.pieces, key));
                let at = (cell[0].rem_euclid(side) + side * cell[1].rem_euclid(side)) as usize;
                let row = if bins.starts.is_empty() {
                    &[][..]
                } else {
                    &bins.indices[bins.starts[at]..bins.starts[at + 1]]
                };
                (row, bins.wide.as_slice())
            }
        } else {
            (&[], &[])
        };
        let mut a = row.iter().copied().peekable();
        let mut b = wide.iter().copied().peekable();
        std::iter::from_fn(move || match (a.peek(), b.peek()) {
            (Some(i), Some(j)) if i <= j => a.next(),
            (Some(_), Some(_)) | (None, Some(_)) => b.next(),
            (Some(_), None) => a.next(),
            (None, None) => None,
        })
        .map(move |i| &self.dynamic[i])
    }

    fn at_static_page<'a>(
        &'a self,
        key: [i32; 2],
        cell: [i32; 2],
        page: Option<&'a StaticPage>,
    ) -> impl Iterator<Item = &'a Piece> + 'a {
        let side = super::PAGE_SIDE as i32;
        let (pieces, direct, row, wide): (&'a [Piece], bool, &[usize], &[usize]) =
            if let Some(page) = page {
                if page.pieces.len() <= 32 {
                    (page.pieces.as_slice(), true, &[], &[])
                } else {
                    let bins = page
                        .fine
                        .get_or_init(|| build_ray_bins_direct(&page.pieces, key));
                    let at = (cell[0].rem_euclid(side) + side * cell[1].rem_euclid(side)) as usize;
                    let row = if bins.starts.is_empty() {
                        &[][..]
                    } else {
                        &bins.indices[bins.starts[at]..bins.starts[at + 1]]
                    };
                    (page.pieces.as_slice(), false, row, bins.wide.as_slice())
                }
            } else {
                (&[], true, &[], &[])
            };
        let mut direct_idx = 0usize;
        let mut a = row.iter().copied().peekable();
        let mut b = wide.iter().copied().peekable();
        std::iter::from_fn(move || {
            if direct {
                if direct_idx < pieces.len() {
                    let p = &pieces[direct_idx];
                    direct_idx += 1;
                    Some(p)
                } else {
                    None
                }
            } else {
                let idx = match (a.peek(), b.peek()) {
                    (Some(i), Some(j)) if i <= j => a.next(),
                    (Some(_), Some(_)) | (None, Some(_)) => b.next(),
                    (Some(_), None) => a.next(),
                    (None, None) => None,
                }?;
                Some(&pieces[idx])
            }
        })
    }

    #[cfg(test)]
    fn at(&self, x: Fx, z: Fx) -> impl Iterator<Item = &Piece> {
        let mut cursor = PageCursor::default();
        self.at_cached_merged_for_test(x, z, &mut cursor)
    }

    #[cfg(test)]
    fn at_cached_merged_for_test<'a>(
        &'a self,
        x: Fx,
        z: Fx,
        cursor: &mut PageCursor<'a>,
    ) -> impl Iterator<Item = &'a Piece> + 'a {
        let side = super::PAGE_SIDE as i32;
        let cell = [x, z].map(|p| (p.raw() >> 32) as i32);
        let key = cell.map(|p| p.div_euclid(side));
        self.ensure_cursor(key, cursor);
        let dyn_page = if self.dynamic.is_empty() {
            None
        } else if cursor.dynamic_bound {
            cursor.dynamic_page
        } else {
            let p = self.query_dynamic_pages().get(&key);
            cursor.dynamic_page = p;
            cursor.dynamic_bound = true;
            p
        };
        let stat_page = if self.static_pages.is_empty() {
            None
        } else if cursor.static_bound {
            cursor.static_page
        } else {
            let p = self.static_pages.get(&key).map(Arc::as_ref);
            cursor.static_page = p;
            cursor.static_bound = true;
            p
        };
        let mut da = self.at_dynamic_page(key, cell, dyn_page).peekable();
        let mut sa = self.at_static_page(key, cell, stat_page).peekable();
        std::iter::from_fn(move || match (da.peek(), sa.peek()) {
            (Some(d), Some(s)) if d.source.id <= s.source.id => da.next(),
            (Some(_), Some(_)) | (None, Some(_)) => sa.next(),
            (Some(_), None) => da.next(),
            (None, None) => None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StructureColumns {
    Dense {
        width: usize,
        cells: Arc<Vec<[u16; 2]>>,
    },
    Sparse(Arc<Vec<([i32; 2], [u16; 2])>>),
}

#[derive(Clone, Debug)]
pub struct Structure {
    pub source: SupportRef,
    pub lo: [i32; 3],
    pub hi: [i32; 3],
    pub stable: bool,
    pub moving: bool,
    pub columns: Option<StructureColumns>,
}

impl PartialEq for Structure {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
            && self.lo == other.lo
            && self.hi == other.hi
            && self.stable == other.stable
            && self.moving == other.moving
            && self.columns.is_some() == other.columns.is_some()
    }
}
impl Eq for Structure {}

/// Merges `[y0, y1)` into a column's `[low, high)` span while ignoring detached
/// high archways/lintels separated by more than 36 world units (`3.6 m` doorway)
/// above an occupied floor, so open portals do not become solid walls for feet.
#[inline]
pub fn merge_structure_span(slot: &mut [u16; 2], y0: u16, y1: u16) {
    if y0 >= y1 {
        return;
    }
    if slot[0] > slot[1] {
        *slot = [y0, y1];
    } else if y1.saturating_add(36) < slot[0] {
        *slot = [y0, y1];
    } else if y0 <= slot[1].saturating_add(36) {
        slot[0] = slot[0].min(y0);
        slot[1] = slot[1].max(y1);
    }
}

impl Structure {
    pub fn from_spans(
        source: SupportRef,
        stable: bool,
        moving: bool,
        spans: &[(i32, i32, u16, u16)],
    ) -> Option<Self> {
        if spans.is_empty() {
            return None;
        }
        let mut lo = [i32::MAX; 3];
        let mut hi = [i32::MIN; 3];
        for &(x, z, y0, y1) in spans {
            if y0 >= y1 {
                continue;
            }
            lo[0] = lo[0].min(x);
            hi[0] = hi[0].max(x);
            lo[1] = lo[1].min(i32::from(y0));
            hi[1] = hi[1].max(i32::from(y1));
            lo[2] = lo[2].min(z);
            hi[2] = hi[2].max(z);
        }
        if lo[0] > hi[0] {
            return None;
        }
        let w = (i64::from(hi[0]) - i64::from(lo[0]) + 1) as usize;
        let d = (i64::from(hi[2]) - i64::from(lo[2]) + 1) as usize;
        let columns = if w.saturating_mul(d) <= 65_536 {
            let mut cells = vec![[u16::MAX, 0u16]; w * d];
            for &(x, z, y0, y1) in spans {
                if y0 >= y1 {
                    continue;
                }
                let idx = (x - lo[0]) as usize + w * (z - lo[2]) as usize;
                merge_structure_span(&mut cells[idx], y0, y1);
            }
            StructureColumns::Dense {
                width: w,
                cells: Arc::new(cells),
            }
        } else {
            let mut sorted: Vec<([i32; 2], [u16; 2])> = spans
                .iter()
                .filter(|&&(_, _, y0, y1)| y0 < y1)
                .map(|&(x, z, y0, y1)| ([x, z], [y0, y1]))
                .collect();
            sorted.sort_unstable_by_key(|&(c, y)| (c, y[0]));
            let mut merged: Vec<([i32; 2], [u16; 2])> = Vec::with_capacity(sorted.len());
            for (c, [y0, y1]) in sorted {
                if let Some((last_c, last_y)) = merged.last_mut() {
                    if *last_c == c {
                        merge_structure_span(last_y, y0, y1);
                        continue;
                    }
                }
                merged.push((c, [y0, y1]));
            }
            StructureColumns::Sparse(Arc::new(merged))
        };
        Some(Self {
            source,
            lo,
            hi,
            stable,
            moving,
            columns: Some(columns),
        })
    }

    pub fn from_dense_grid(
        source: SupportRef,
        stable: bool,
        moving: bool,
        lo: [i32; 3],
        hi: [i32; 3],
        width: usize,
        cells: Vec<[u16; 2]>,
    ) -> Option<Self> {
        if lo[0] > hi[0] || lo[2] > hi[2] || lo[1] >= hi[1] {
            return None;
        }
        Some(Self {
            source,
            lo,
            hi,
            stable,
            moving,
            columns: Some(StructureColumns::Dense {
                width,
                cells: Arc::new(cells),
            }),
        })
    }

    #[inline]
    pub fn page_bounds(&self) -> ([i32; 2], [i32; 2]) {
        let side = super::PAGE_SIDE as i32;
        (
            [self.lo[0].div_euclid(side), self.lo[2].div_euclid(side)],
            [self.hi[0].div_euclid(side), self.hi[2].div_euclid(side)],
        )
    }

    #[inline]
    pub fn mark_pages(&self, dirty: &mut Changed) {
        let (p0, p1) = self.page_bounds();
        for pz in p0[1]..=p1[1] {
            for px in p0[0]..=p1[0] {
                dirty.pages.insert([px, pz]);
            }
        }
    }

    #[inline]
    pub fn column_at(&self, x: i32, z: i32) -> Option<[u16; 2]> {
        if x < self.lo[0] || x > self.hi[0] || z < self.lo[2] || z > self.hi[2] {
            return None;
        }
        match self.columns.as_ref()? {
            StructureColumns::Dense { width, cells } => {
                let pair = cells[(x - self.lo[0]) as usize + width * (z - self.lo[2]) as usize];
                (pair[0] < pair[1]).then_some(pair)
            }
            StructureColumns::Sparse(list) => list
                .binary_search_by_key(&[x, z], |&(c, _)| c)
                .ok()
                .map(|i| list[i].1),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Structures {
    items: Arc<Vec<Structure>>,
    pages: std::sync::OnceLock<BTreeMap<[i32; 2], Vec<usize>>>,
}

impl PartialEq for Structures {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.items, &other.items) || *self.items == *other.items
    }
}
impl Eq for Structures {}

impl Structures {
    pub fn from_sorted(items: Vec<Structure>) -> Self {
        debug_assert!(items.windows(2).all(|w| w[0].source.id < w[1].source.id));
        Self {
            items: Arc::new(items),
            pages: std::sync::OnceLock::new(),
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    #[inline]
    pub fn items(&self) -> &[Structure] {
        &self.items
    }

    pub fn validity(&self, source: SupportRef) -> Validity {
        let Ok(idx) = self.items.binary_search_by_key(&source.id, |s| s.source.id) else {
            return Validity::Removed;
        };
        let item = &self.items[idx];
        if item.moving {
            Validity::Moving
        } else if !item.stable {
            Validity::Unsupported
        } else if item.source.content != source.content || item.source.pose != source.pose {
            Validity::Removed
        } else {
            Validity::Supported
        }
    }

    pub fn changes(&self, next: &Self, dirty: &mut Changed) {
        if dirty.all || Arc::ptr_eq(&self.items, &next.items) {
            return;
        }
        let (a, b) = (self.items.as_slice(), next.items.as_slice());
        let (mut ia, mut ib) = (0usize, 0usize);
        while ia < a.len() && ib < b.len() {
            match a[ia].source.id.cmp(&b[ib].source.id) {
                std::cmp::Ordering::Less => {
                    a[ia].mark_pages(dirty);
                    ia += 1;
                }
                std::cmp::Ordering::Greater => {
                    b[ib].mark_pages(dirty);
                    ib += 1;
                }
                std::cmp::Ordering::Equal => {
                    let x = &a[ia];
                    let y = &b[ib];
                    if x.source != y.source
                        || x.lo != y.lo
                        || x.hi != y.hi
                        || x.stable != y.stable
                        || x.moving != y.moving
                    {
                        x.mark_pages(dirty);
                        y.mark_pages(dirty);
                    }
                    ia += 1;
                    ib += 1;
                }
            }
        }
        for rest in &a[ia..] {
            rest.mark_pages(dirty);
        }
        for rest in &b[ib..] {
            rest.mark_pages(dirty);
        }
    }

    fn page_map(&self) -> &BTreeMap<[i32; 2], Vec<usize>> {
        self.pages.get_or_init(|| {
            let mut map: BTreeMap<[i32; 2], Vec<usize>> = BTreeMap::new();
            for (idx, item) in self.items.iter().enumerate() {
                let (p0, p1) = item.page_bounds();
                for pz in p0[1]..=p1[1] {
                    for px in p0[0]..=p1[0] {
                        map.entry([px, pz]).or_default().push(idx);
                    }
                }
            }
            map
        })
    }

    pub fn touches(&self, lo: [i32; 2], hi: [i32; 2]) -> bool {
        if self.items.is_empty() || lo[0] > hi[0] || lo[1] > hi[1] {
            return false;
        }
        if self.items.len() <= 8 {
            return self.items.iter().any(|item| {
                item.lo[0] <= hi[0]
                    && item.hi[0] >= lo[0]
                    && item.lo[2] <= hi[1]
                    && item.hi[2] >= lo[1]
            });
        }
        let side = super::PAGE_SIDE as i32;
        let p0 = [lo[0].div_euclid(side), lo[1].div_euclid(side)];
        let p1 = [hi[0].div_euclid(side), hi[1].div_euclid(side)];
        let map = self.page_map();
        for pz in p0[1]..=p1[1] {
            for px in p0[0]..=p1[0] {
                if let Some(indices) = map.get(&[px, pz]) {
                    if indices.iter().any(|&idx| {
                        let item = &self.items[idx];
                        item.lo[0] <= hi[0]
                            && item.hi[0] >= lo[0]
                            && item.lo[2] <= hi[1]
                            && item.hi[2] >= lo[1]
                    }) {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn for_each_at(&self, x: i32, z: i32, mut f: impl FnMut(&Structure)) {
        if self.items.is_empty() {
            return;
        }
        if self.items.len() <= 8 {
            for item in self.items.iter() {
                if x >= item.lo[0] && x <= item.hi[0] && z >= item.lo[2] && z <= item.hi[2] {
                    f(item);
                }
            }
            return;
        }
        let side = super::PAGE_SIDE as i32;
        let key = [x.div_euclid(side), z.div_euclid(side)];
        if let Some(indices) = self.page_map().get(&key) {
            for &idx in indices {
                let item = &self.items[idx];
                if x >= item.lo[0] && x <= item.hi[0] && z >= item.lo[2] && z <= item.hi[2] {
                    f(item);
                }
            }
        }
    }

    pub fn save_baseline(&self, b: &mut fx::blob::Blob) {
        b.u32(self.items.len() as u32);
        for item in self.items.iter() {
            b.u8(item.source.kind);
            b.u64(item.source.id);
            b.u64(item.source.content);
            b.u64(item.source.pose);
            for v in item.lo {
                b.i32(v);
            }
            for v in item.hi {
                b.i32(v);
            }
            b.bool(item.stable);
            b.bool(item.moving);
        }
    }

    pub fn load_baseline(s: &mut fx::blob::Scan) -> Option<Self> {
        let count = s.u32() as usize;
        if count == 0 || count > 1 << 18 || count > s.left() / 51 {
            return None;
        }
        let mut items = Vec::with_capacity(count);
        let mut last_id = None;
        for _ in 0..count {
            let source = SupportRef {
                kind: s.u8(),
                id: s.u64(),
                content: s.u64(),
                pose: s.u64(),
            };
            let lo = [s.i32(), s.i32(), s.i32()];
            let hi = [s.i32(), s.i32(), s.i32()];
            let stable = s.bool();
            let moving = s.bool();
            if source.kind != STRUCTURE_KIND
                || last_id.is_some_and(|prev| prev >= source.id)
                || (0..3).any(|a| lo[a] > hi[a])
                || (0..3).any(|a| {
                    lo[a].unsigned_abs() > Fx::MAX_SAFE_COORD as u32
                        || hi[a].unsigned_abs() > Fx::MAX_SAFE_COORD as u32
                })
                || !s.ok()
            {
                return None;
            }
            last_id = Some(source.id);
            items.push(Structure {
                source,
                lo,
                hi,
                stable,
                moving,
                columns: None,
            });
        }
        Some(Self::from_sorted(items))
    }
}

fn apply_structures_sample(
    structures: &Structures,
    excluded_structure: Option<u64>,
    ix: i32,
    iz: i32,
    contact_y: Option<Fx>,
    base_height: Fx,
    result: &mut Sample,
    cell_clean: &mut bool,
) {
    structures.for_each_at(ix, iz, |s| {
        if Some(s.source.id) == excluded_structure {
            return;
        }
        let Some([s_lo, s_hi]) = s.column_at(ix, iz) else {
            return;
        };
        let lo_fx = Fx::from_int(i32::from(s_lo));
        let hi_fx = Fx::from_int(i32::from(s_hi));
        if lo_fx > base_height.add(Fx::from_int(2)) || !s.stable || s.moving {
            *cell_clean = false;
        }
        if contact_y.is_some_and(|cy| cy < lo_fx.sub(Fx::from_int(2))) {
            return;
        }
        if s.moving || !s.stable {
            if hi_fx >= base_height && contact_y.is_none_or(|cy| cy <= hi_fx.add(Fx::from_int(2))) {
                let cur_dyn = (result.source.kind == 1 || result.source.kind == STRUCTURE_KIND)
                    && result.validity != Validity::Supported;
                let wins = hi_fx > result.height
                    || (hi_fx == result.height
                        && (!cur_dyn
                            || (result.source.kind == STRUCTURE_KIND
                                && s.source.id < result.source.id)));
                if wins {
                    *result = Sample {
                        height: hi_fx,
                        source: s.source,
                        validity: if s.moving {
                            Validity::Moving
                        } else {
                            Validity::Unsupported
                        },
                    };
                }
            }
        } else {
            let cur_dyn = (result.source.kind == 1 || result.source.kind == STRUCTURE_KIND)
                && result.validity != Validity::Supported;
            let wins = hi_fx > result.height
                || (hi_fx == result.height
                    && !cur_dyn
                    && (result.validity != Validity::Supported
                        || (result.source.kind == STRUCTURE_KIND
                            && s.source.id < result.source.id)));
            if wins {
                *result = Sample {
                    height: hi_fx,
                    source: s.source,
                    validity: Validity::Supported,
                };
            }
        }
    });
}

impl Rubble {
    /// Piece identity is independent of column heights. Changing legacy
    /// fallback mode also changes support only on the columns it can own.
    pub fn mark_support_changes(&self, next: &Self, dirty: &mut Changed) {
        self.3.changes(&next.3, dirty);
        self.5.changes(&next.5, dirty);
        if self.3.catalogued != next.3.catalogued && !dirty.all {
            for (at, _) in self.0.iter().chain(next.0.iter()) {
                dirty
                    .pages
                    .insert(at.map(|v| v.div_euclid(super::PAGE_SIDE as i32)));
            }
        }
    }
    pub fn with_sources(mut self, sources: Sources) -> Self {
        self.3 = sources;
        self
    }
    pub fn with_structures(mut self, structures: Structures) -> Self {
        self.5 = structures;
        self
    }
    pub fn sources(&self) -> &Sources {
        &self.3
    }
    pub fn structures(&self) -> &Structures {
        &self.5
    }
    pub fn replace_sources(&mut self, sources: Sources) {
        self.3 = sources;
    }
    pub fn replace_structures(&mut self, structures: Structures) {
        self.5 = structures;
    }
    pub fn take_sources(&mut self) -> Sources {
        std::mem::take(&mut self.3)
    }
    pub fn take_structures(&mut self) -> Structures {
        std::mem::take(&mut self.5)
    }
    pub fn support_changes(&self) -> &Changed {
        &self.4
    }
    pub fn set_support_changes(&mut self, changed: Changed) {
        self.4 = changed;
    }
    fn source_validity(&self, source: SupportRef) -> Validity {
        if source.kind == STRUCTURE_KIND {
            return self.5.validity(source);
        }
        if source.kind == 2 {
            let at = [(source.id >> 32) as u32 as i32, source.id as u32 as i32];
            return if !self.3.catalogued
                && self.get(&at).is_some_and(|h| u64::from(*h) == source.content)
            {
                Validity::Supported
            } else {
                Validity::Removed
            };
        }
        self.3.validity(source)
    }
}

impl Probe<'_> {
    pub fn source_validity(&self, source: SupportRef) -> Validity {
        if source.kind == STRUCTURE_KIND && Some(source.id) == self.excluded_structure {
            return Validity::Removed;
        }
        self.rubble.map_or(
            if source.kind == 0 {
                Validity::Supported
            } else {
                Validity::Removed
            },
            |r| r.source_validity(source),
        )
    }
    pub fn support_sample(&mut self, x: Fx, z: Fx) -> Sample {
        self.support_sample_at(x, z, None)
    }
    pub(super) fn support_sample_at(&mut self, x: Fx, z: Fx, contact_y: Option<Fx>) -> Sample {
        let at = [x, z].map(|p| (p.raw() >> 32) as i32);
        let height = Fx::from_int(self.floor(at[0], at[1]));
        let mut result = Sample {
            height,
            source: SupportRef::default(),
            validity: Validity::Unsupported,
        };
        if at[0] < 0 || at[1] < 0 || at[0] >= self.world.nx as i32 || at[1] >= self.world.nz as i32
        {
            return result;
        }
        let y = height.to_int_trunc();
        if y > 0 && y <= self.world.ny as i32 {
            let material = self.world.material(at[0] as u32, (y - 1) as u32, at[1] as u32);
            if material != voxel::store::AIR && !self.yields(material) {
                result.source = SupportRef {
                    kind: 0,
                    id: 0,
                    content: mix(y as u64, u64::from(material)),
                    pose: 0,
                };
                result.validity = Validity::Supported;
            }
        }
        if let Some(rubble) = self.rubble {
            if !rubble.3.catalogued
                && result.validity != Validity::Supported
                && rubble
                    .get(&at)
                    .is_some_and(|h| Fx::from_int(i32::from(*h)) == height)
            {
                result = Sample {
                    height,
                    source: SupportRef {
                        kind: 2,
                        id: (u64::from(at[0] as u32) << 32) | u64::from(at[1] as u32),
                        content: y as u64,
                        pose: 0,
                    },
                    validity: Validity::Supported,
                };
            }
            // Query `!stable` (`dynamic`) first in ascending `source.id` order:
            // any unstable hit strictly overrides terrain/static floor, with
            // equal-height ties broken by lowest `source.id`.
            for piece in rubble.3.dynamic_at_cached(x, z, &mut self.support_page) {
                if contact_y.is_some_and(|y| y < piece.low[1]) {
                    continue;
                }
                if let Some(upper) = piece.rounded_upper() {
                    let moving = result.source.kind == 1 && result.validity != Validity::Supported;
                    if upper < height
                        || contact_y.is_some_and(|y| y > upper)
                        || (moving && upper <= result.height)
                    {
                        continue;
                    }
                }
                let Some(top) = piece.top(x, z) else {
                    continue;
                };
                let rounded = ceil_fx(top);
                if rounded >= height && contact_y.is_none_or(|y| y >= piece.low[1] && y <= rounded)
                {
                    if result.source.kind != 1
                        || result.validity == Validity::Supported
                        || rounded > result.height
                    {
                        result = Sample {
                            height: rounded,
                            source: piece.source,
                            validity: if piece.moving {
                                Validity::Moving
                            } else {
                                Validity::Unsupported
                            },
                        };
                    }
                }
            }
            // Query `stable` (`static_pages`) only when neither terrain nor any
            // unstable piece already claimed the column.
            if result.validity != Validity::Supported && result.source.kind != 1 {
                for piece in rubble.3.static_at_cached(x, z, &mut self.support_page) {
                    if let Some(upper) = piece.rounded_upper() {
                        if upper < height {
                            continue;
                        }
                    }
                    let Some(top) = piece.top(x, z) else {
                        continue;
                    };
                    let rounded = ceil_fx(top);
                    if rounded == height {
                        result = Sample {
                            height,
                            source: piece.source,
                            validity: Validity::Supported,
                        };
                        break;
                    }
                }
            }
            if !rubble.5.is_empty() {
                let mut dummy_clean = true;
                apply_structures_sample(
                    &rubble.5,
                    self.excluded_structure,
                    at[0],
                    at[1],
                    contact_y,
                    height,
                    &mut result,
                    &mut dummy_clean,
                );
            }
        }
        result
    }
    /// Exact `support_sample_at(x, z, Some(y))` plus whether the integer column
    /// has no overlapping piece capable of changing the sample. Stable pieces
    /// cannot replace established terrain. A clean sample is invariant across
    /// fractional `(x, z)` within that cell and across `y`.
    pub fn support_sample_cell(&mut self, x: Fx, y: Fx, z: Fx) -> (Sample, bool) {
        let at = [x, z].map(|p| (p.raw() >> 32) as i32);
        let height = Fx::from_int(self.floor(at[0], at[1]));
        let mut result = Sample {
            height,
            source: SupportRef::default(),
            validity: Validity::Unsupported,
        };
        if at[0] < 0 || at[1] < 0 || at[0] >= self.world.nx as i32 || at[1] >= self.world.nz as i32
        {
            return (result, true);
        }
        let hy = height.to_int_trunc();
        if hy > 0 && hy <= self.world.ny as i32 {
            let material = self.world.material(at[0] as u32, (hy - 1) as u32, at[1] as u32);
            if material != voxel::store::AIR && !self.yields(material) {
                result.source = SupportRef {
                    kind: 0,
                    id: 0,
                    content: mix(hy as u64, u64::from(material)),
                    pose: 0,
                };
                result.validity = Validity::Supported;
            }
        }
        let mut cell_clean = true;
        if let Some(rubble) = self.rubble {
            if !rubble.3.catalogued
                && result.validity != Validity::Supported
                && rubble
                    .get(&at)
                    .is_some_and(|h| Fx::from_int(i32::from(*h)) == height)
            {
                result = Sample {
                    height,
                    source: SupportRef {
                        kind: 2,
                        id: (u64::from(at[0] as u32) << 32) | u64::from(at[1] as u32),
                        content: hy as u64,
                        pose: 0,
                    },
                    validity: Validity::Supported,
                };
            }
            let supported_terrain = result.validity == Validity::Supported;
            for piece in rubble.3.dynamic_at_cached(x, z, &mut self.support_page) {
                let overlaps = (piece.low[0].raw() >> 32) as i32 <= at[0]
                    && at[0] <= (piece.high[0].raw() >> 32) as i32
                    && (piece.low[2].raw() >> 32) as i32 <= at[1]
                    && at[1] <= (piece.high[2].raw() >> 32) as i32;
                if !overlaps {
                    continue;
                }
                cell_clean = false;
                if y < piece.low[1] {
                    continue;
                }
                if let Some(upper) = piece.rounded_upper() {
                    let moving = result.source.kind == 1 && result.validity != Validity::Supported;
                    if upper < height || y > upper || (moving && upper <= result.height) {
                        continue;
                    }
                }
                let Some(top) = piece.top(x, z) else {
                    continue;
                };
                let rounded = ceil_fx(top);
                if rounded >= height && y >= piece.low[1] && y <= rounded {
                    if result.source.kind != 1
                        || result.validity == Validity::Supported
                        || rounded > result.height
                    {
                        result = Sample {
                            height: rounded,
                            source: piece.source,
                            validity: if piece.moving {
                                Validity::Moving
                            } else {
                                Validity::Unsupported
                            },
                        };
                    }
                }
            }
            if !supported_terrain && result.source.kind != 1 {
                for piece in rubble.3.static_at_cached(x, z, &mut self.support_page) {
                    let overlaps = floor_fx_i32(piece.low[0]) <= at[0]
                        && at[0] <= floor_fx_i32(piece.high[0])
                        && floor_fx_i32(piece.low[2]) <= at[1]
                        && at[1] <= floor_fx_i32(piece.high[2]);
                    if !overlaps {
                        continue;
                    }
                    cell_clean = false;
                    if result.validity == Validity::Supported {
                        break;
                    }
                    if let Some(upper) = piece.rounded_upper() {
                        if upper < height {
                            continue;
                        }
                    }
                    let Some(top) = piece.top(x, z) else {
                        continue;
                    };
                    let rounded = ceil_fx(top);
                    if rounded == height {
                        result = Sample {
                            height,
                            source: piece.source,
                            validity: Validity::Supported,
                        };
                        break;
                    }
                }
            }
            if !rubble.5.is_empty() {
                apply_structures_sample(
                    &rubble.5,
                    self.excluded_structure,
                    at[0],
                    at[1],
                    Some(y),
                    height,
                    &mut result,
                    &mut cell_clean,
                );
            }
        }
        (result, cell_clean)
    }
    /// Moving pieces obstruct a foot even though they are never terrain floor.
    pub fn foot_floor(&mut self, x: Fx, z: Fx) -> Fx {
        self.foot_floor_below(x, z, Fx::MAX)
    }
    /// Foot-level obstruction query bounded by the walker's hip ceiling so
    /// airborne canopy or shrapnel passing overhead cannot pull soles skyward.
    pub fn foot_floor_below(&mut self, x: Fx, z: Fx, ceiling: Fx) -> Fx {
        self.foot_floor_cell(x, z, ceiling).0
    }
    /// Exact `foot_floor_below` plus whether the integer column has zero
    /// overlapping unstable pieces below `ceiling` above the terrain floor.
    pub fn foot_floor_cell(&mut self, x: Fx, z: Fx, ceiling: Fx) -> (Fx, bool) {
        let ix = floor_fx_i32(x);
        let iz = floor_fx_i32(z);
        let base = Fx::from_int(self.floor(ix, iz));
        let mut height = base;
        let mut cell_clean = true;
        if let Some(rubble) = self.rubble {
            for piece in rubble.3.dynamic_at_cached(x, z, &mut self.support_page) {
                if piece.low[1] >= ceiling
                    || piece.rounded_upper().is_some_and(|upper| upper <= base)
                {
                    continue;
                }
                let overlaps = floor_fx_i32(piece.low[0]) <= ix
                    && ix <= floor_fx_i32(piece.high[0])
                    && floor_fx_i32(piece.low[2]) <= iz
                    && iz <= floor_fx_i32(piece.high[2]);
                if !overlaps {
                    continue;
                }
                cell_clean = false;
                if piece.rounded_upper().is_some_and(|upper| upper <= height) {
                    continue;
                }
                if let Some(top) = piece.top(x, z) {
                    height = height.max(ceil_fx(top));
                }
            }
            if !rubble.5.is_empty() {
                let excluded = self.excluded_structure;
                rubble.5.for_each_at(ix, iz, |s| {
                    if Some(s.source.id) == excluded {
                        return;
                    }
                    let Some([s_lo, s_hi]) = s.column_at(ix, iz) else {
                        return;
                    };
                    let lo_fx = Fx::from_int(i32::from(s_lo));
                    let hi_fx = Fx::from_int(i32::from(s_hi));
                    if lo_fx > base || !s.stable || s.moving {
                        cell_clean = false;
                    }
                    if lo_fx >= ceiling || hi_fx <= height {
                        return;
                    }
                    height = hi_fx;
                });
            }
        }
        (height, cell_clean)
    }
}

impl Surface for std::cell::RefCell<Probe<'_>> {
    fn sample(&self, x: Fx, y: Fx, z: Fx) -> Sample {
        self.borrow_mut().support_sample_at(x, z, Some(y))
    }
    fn validity(&self, source: SupportRef) -> Validity {
        self.borrow().source_validity(source)
    }
}
impl Surface for std::cell::RefCell<&mut Probe<'_>> {
    fn sample(&self, x: Fx, y: Fx, z: Fx) -> Sample {
        self.borrow_mut().support_sample_at(x, z, Some(y))
    }
    fn validity(&self, source: SupportRef) -> Validity {
        self.borrow().source_validity(source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn piece() -> Piece {
        Piece {
            source: SupportRef {
                kind: 1,
                id: 7,
                content: 1,
                pose: 2,
            },
            position: [
                Fx::from_ratio(129, 2),
                Fx::from_ratio(39, 2),
                Fx::from_ratio(129, 2),
            ],
            basis: [
                [Fx::ONE, Fx::ZERO, Fx::ZERO],
                [Fx::ZERO, Fx::ONE, Fx::ZERO],
                [Fx::ZERO, Fx::ZERO, Fx::ONE],
            ],
            low: [Fx::from_int(64), Fx::from_int(19), Fx::from_int(64)],
            high: [Fx::from_int(65), Fx::from_int(20), Fx::from_int(65)],
            centre: [Fx::ZERO; 3],
            shape: 1,
            side: 1,
            mm: 100,
            stable: true,
            moving: false,
        }
    }
    #[test]
    fn empty_support_catalogue_mode_changes_are_quiet_in_both_directions_and_after_restore() {
        let cold = Sources::default();
        let live = Sources::new(vec![]);
        for (old, next) in [(&cold, &live), (&live, &cold)] {
            let mut dirty = Changed::default();
            old.changes(next, &mut dirty);
            assert!(
                dirty.is_empty(),
                "empty catalogue mode must not invent a global support edit"
            );
            let mut bytes = fx::blob::Blob::new();
            old.save_baseline(&mut bytes);
            let restored = Sources::load_baseline(&mut fx::blob::Scan::new(&bytes.v)).unwrap();
            restored.changes(next, &mut dirty);
            assert!(dirty.is_empty());
            dirty.pages.insert([7, 9]);
            old.changes(next, &mut dirty);
            assert!(!dirty.all);
            assert_eq!(dirty.pages.len(), 1, "existing edits must be retained");
        }
    }
    #[test]
    fn real_support_piece_changes_keep_old_and_new_pages_and_nonempty_mode_changes() {
        let p = piece();
        let old = Sources::new(vec![p.clone()]);
        for case in 0..7 {
            let mut next = p.clone();
            match case {
                0 => next.source.content += 1,
                1 => next.source.pose += 1,
                2 => {
                    next.moving = true;
                    next.stable = false;
                }
                3 => next.source.id += 1,
                4 => {
                    next.position[0] = next.position[0].add(Fx::from_int(256));
                    next.low[0] = next.low[0].add(Fx::from_int(256));
                    next.high[0] = next.high[0].add(Fx::from_int(256));
                }
                5 => {
                    next.side = 2;
                    next.shape = 3;
                }
                _ => {}
            }
            let next = Sources::new(if case == 6 { vec![] } else { vec![next] });
            let mut dirty = Changed::default();
            old.changes(&next, &mut dirty);
            assert!(!dirty.all, "real piece edits remain addressed");
            assert!(dirty.touches([64, 64], [65, 65]), "old footprint missing for case{case}");
            if case == 4 {
                assert!(dirty.touches([320, 64], [321, 65]), "new footprint missing");
            }
            assert!(!dirty.touches([10000, 10000], [10001, 10001]));
        }
        let cold = Sources::default();
        for (a, b) in [(&cold, &old), (&old, &cold)] {
            let mut dirty = Changed::default();
            a.changes(b, &mut dirty);
            assert!(dirty.all, "nonempty catalogue transitions retain conservative invalidation");
            assert!(dirty.touches([64, 64], [65, 65]));
        }
    }
    #[test]
    fn empty_piece_mode_changes_still_invalidate_real_legacy_columns_locally() {
        let world = voxel::World::new(128, 64, 128, 4096, Box::new(Ground));
        let legacy = Rubble::from_sorted(vec![([64, 64], 20)]);
        let live = legacy.clone().with_sources(Sources::new(vec![]));
        let x = Fx::from_int(64);
        let mut before = Probe::new(&world).with_rubble(&legacy);
        let sample = before.support_sample(x, x);
        assert_eq!((sample.validity, sample.source.kind), (Validity::Supported, 2));
        let mut after = Probe::new(&world).with_rubble(&live);
        assert_eq!(after.source_validity(sample.source), Validity::Removed);
        assert_eq!(after.support_sample(x, x).validity, Validity::Unsupported);
        for (a, b) in [(&legacy, &live), (&live, &legacy)] {
            let mut dirty = Changed::default();
            a.mark_support_changes(b, &mut dirty);
            assert!(!dirty.all);
            assert!(dirty.touches([64, 64], [64, 64]));
            assert!(!dirty.touches([1000, 1000], [1001, 1001]));
        }
        let cold = Rubble::new();
        let empty = Rubble::new().with_sources(Sources::new(vec![]));
        let mut quiet = Changed::default();
        cold.mark_support_changes(&empty, &mut quiet);
        assert!(quiet.is_empty());
    }
    #[test]
    fn support_baseline_restore_preserves_exact_pending_events_without_a_cold_birth() {
        let old = Sources::new(vec![piece()]);
        let mut p_next = piece();
        p_next.source.pose += 1;
        p_next.moving = true;
        p_next.stable = false;
        let next = Sources::new(vec![p_next]);
        let mut bytes = fx::blob::Blob::new();
        old.save_baseline(&mut bytes);
        let restored = Sources::load_baseline(&mut fx::blob::Scan::new(&bytes.v)).unwrap();
        assert_eq!(old, restored);
        let mut a = Changed::default();
        let mut b = Changed::default();
        old.changes(&next, &mut a);
        restored.changes(&next, &mut b);
        assert_eq!(a, b);
        assert!(a.touches([64, 64], [65, 65]));
        assert!(!a.touches([1000, 1000], [1001, 1001]));
        let mut quiet = Changed::default();
        restored.changes(&old, &mut quiet);
        assert!(quiet.is_empty());
        assert!(
            Sources::load_baseline(&mut fx::blob::Scan::new(&bytes.v[..bytes.v.len() - 1]))
                .is_none()
        );
        let cold = Sources::default();
        let mut raw = fx::blob::Blob::new();
        cold.save_baseline(&mut raw);
        assert_eq!(
            cold,
            Sources::load_baseline(&mut fx::blob::Scan::new(&raw.v)).unwrap()
        );
    }

    #[test]
    fn support_dense_page_queries_keep_exact_rays_and_catalogue_order() {
        let mut pieces = Vec::new();
        for z in 0..64 {
            for x in 0..64 {
                let mut p = piece();
                p.source.id = (1 + x + 64 * z) as u64;
                p.position = [Fx::from_int(x), Fx::from_int(19), Fx::from_int(z)];
                let skin = Fx::from_ratio(49, 100);
                p.low = p.position.map(|v| v.sub(skin));
                p.high = p.position.map(|v| v.add(skin));
                pieces.push(p);
            }
        }
        let mut large = piece();
        large.source.id = 0;
        large.position = [Fx::ZERO, Fx::from_int(19), Fx::ZERO];
        large.low = [Fx::from_int(-64), Fx::from_ratio(1851, 100), Fx::from_int(-64)];
        large.high = [Fx::from_int(64), Fx::from_ratio(1949, 100), Fx::from_int(64)];
        pieces.push(large);
        let sources = Sources::new(pieces);
        let ordered: Vec<_> = sources.ordered_all_iter().cloned().collect();
        let mut cursor = PageCursor::default();
        let q = Fx::from_ratio(17, 4);
        assert!(
            sources.at(q, q).count() < 128,
            "a sole ray must not visit all 4096 pieces in one dirty page"
        );
        for [x, z] in [
            [q, q],
            [Fx::ZERO, Fx::ZERO],
            [Fx::from_int(8), Fx::from_int(8)],
            [Fx::from_ratio(-1, 4), Fx::ZERO],
            [Fx::from_ratio(253, 4), Fx::from_int(63)],
        ] {
            let expected: Vec<_> = ordered
                .iter()
                .filter_map(|p| p.top(x, z).map(|y| (p.source.id, y)))
                .collect();
            let actual: Vec<_> = sources
                .at(x, z)
                .filter_map(|p| p.top(x, z).map(|y| (p.source.id, y)))
                .collect();
            assert_eq!(actual, expected, "fine bins preserve exact cell skins, boundaries and source order");
            let cached: Vec<_> = sources
                .at_cached_merged_for_test(x, z, &mut cursor)
                .filter_map(|p| p.top(x, z).map(|y| (p.source.id, y)))
                .collect();
            assert_eq!(cached, expected, "page ownership never caches an individual occupied ray");
        }
    }
    #[test]
    fn support_page_cursor_rebinds_equal_height_sources_wake_remove_and_restore() {
        let original = Sources::new(vec![piece()]);
        let mut replacement = piece();
        replacement.source.id += 1;
        replacement.source.content += 1;
        let mut awake = piece();
        awake.source.pose += 1;
        awake.stable = false;
        awake.moving = true;
        let mut blob = fx::blob::Blob::new();
        original.save_baseline(&mut blob);
        let restored = Sources::load_baseline(&mut fx::blob::Scan::new(&blob.v)).unwrap();
        let catalogues = [
            Sources::default(),
            original,
            Sources::new(vec![replacement]),
            Sources::new(vec![awake]),
            Sources::new(vec![]),
            restored,
        ];
        let mut cursor = PageCursor::default();
        for _ in 0..2 {
            for sources in &catalogues {
                let ordered: Vec<_> = sources.ordered_all_iter().cloned().collect();
                for [x, z] in [
                    [Fx::from_ratio(129, 2); 2],
                    [Fx::from_int(65), Fx::from_int(64)],
                    [Fx::from_int(-1); 2],
                    [Fx::from_ratio(129, 2); 2],
                ] {
                    let ray = |p: &Piece| p.top(x, z).map(|top| (p.source, p.stable, p.moving, top));
                    let expected: Vec<_> = ordered.iter().filter_map(ray).collect();
                    let cached: Vec<_> = sources
                        .at_cached_merged_for_test(x, z, &mut cursor)
                        .filter_map(ray)
                        .collect();
                    assert_eq!(cached, expected, "same page/height must retain actual source and occupied geometry");
                }
            }
        }
    }
    #[test]
    fn support_source_events_include_equal_height_replacement_wake_pose_and_remove() {
        let p = piece();
        let old = Sources::new(vec![p.clone()]);
        let mut quiet = Changed::default();
        old.changes(&old, &mut quiet);
        assert!(quiet.is_empty());
        for case in 0..4 {
            let mut next = p.clone();
            match case {
                0 => next.source.id += 1,
                1 => {
                    next.stable = false;
                    next.moving = true;
                }
                2 => next.source.pose += 1,
                _ => {}
            }
            let next = Sources::new(if case == 3 { vec![] } else { vec![next] });
            let mut dirty = Changed::default();
            old.changes(&next, &mut dirty);
            assert!(dirty.touches([64, 64], [65, 65]));
            assert!(!dirty.touches([512, 512], [520, 520]));
            assert_eq!(
                next.validity(p.source),
                match case {
                    0 | 3 => Validity::Removed,
                    _ => Validity::Moving,
                }
            );
        }
    }
    #[test]
    fn support_ray_visits_occupied_intervals_and_preserves_shape_holes() {
        let mut p = piece();
        p.side = 2;
        p.mm = 100;
        p.centre = [Fx::ZERO; 3];
        p.position = [Fx::from_int(64), Fx::from_int(19), Fx::from_int(64)];
        p.low = [Fx::from_ratio(127, 2), Fx::from_ratio(37, 2), Fx::from_ratio(127, 2)];
        p.high = [Fx::from_ratio(131, 2), Fx::from_ratio(41, 2), Fx::from_ratio(131, 2)];
        p.shape = 1 | (1 << 2); // Two cells vertically; the neighbouring column is empty.
        assert_eq!(p.top(Fx::from_int(64), Fx::from_int(64)), Some(Fx::from_ratio(2049, 100)));
        assert_eq!(p.top(Fx::from_int(65), Fx::from_int(64)), None);
        p.shape = 3;
        assert_eq!(
            p.top(Fx::from_ratio(129, 2), Fx::from_int(64)),
            None,
            "cell-skin gaps must not become support"
        );
    }
    struct Ground;
    impl voxel::Generator for Ground {
        fn material(&self, _: u32, y: u32, _: u32) -> u16 {
            u16::from(y < 16)
        }
    }
    #[test]
    fn support_buried_and_overhead_rays_preserve_floor_and_live_carrier() {
        let world = voxel::World::new(128, 128, 128, 4096, Box::new(Ground));
        let layer = |id: u64, y: i32, moving: bool| {
            let mut p = piece();
            p.source.id = id;
            p.position[1] = Fx::from_ratio(2 * y + 1, 2);
            p.low[1] = Fx::from_int(y);
            p.high[1] = Fx::from_int(y + 1);
            p.stable = !moving;
            p.moving = moving;
            p
        };
        for (above, floor, validity, id) in [
            (None, 20, Validity::Supported, 7),
            (Some(19), 20, Validity::Moving, 8),
            (Some(21), 22, Validity::Supported, 7),
            (Some(100), 101, Validity::Supported, 7),
        ] {
            let mut pieces: Vec<_> = [-2, 0, 4, 9, 14]
                .into_iter()
                .enumerate()
                .map(|(i, y)| layer(i as u64 + 1, y, true))
                .collect();
            pieces.push(layer(7, 19, false));
            if let Some(y) = above {
                pieces.push(layer(8, y, true));
            }
            let rubble = Rubble::from_sorted(vec![([64, 64], 20)]).with_sources(Sources::new(pieces));
            let surface = std::cell::RefCell::new(Probe::new(&world).with_rubble(&rubble));
            let x = Fx::from_ratio(129, 2);
            assert_eq!(surface.borrow_mut().foot_floor(x, x), Fx::from_int(floor));
            let sample = surface.sample(x, Fx::from_int(20), x);
            assert_eq!(
                (sample.height, sample.validity, sample.source.id),
                (Fx::from_int(20), validity, id)
            );
        }
    }
    #[test]
    fn support_moving_piece_is_obstruction_but_never_ready_floor() {
        let world = voxel::World::new(128, 64, 128, 4096, Box::new(Ground));
        let p = piece();
        let stable =
            Rubble::from_sorted(vec![([64, 64], 20)]).with_sources(Sources::new(vec![p.clone()]));
        let mut probe = Probe::new(&world).with_rubble(&stable);
        let x = Fx::from_ratio(129, 2);
        let sample = probe.support_sample(x, x);
        assert_eq!(sample.source.id, 7);
        assert_eq!(sample.validity, Validity::Supported);
        let moving = Rubble::new().with_sources(Sources::new(vec![Piece {
            moving: true,
            stable: false,
            ..p
        }]));
        let mut probe = Probe::new(&world).with_rubble(&moving);
        assert_eq!(probe.floor(64, 64), 16);
        assert_eq!(probe.foot_floor(x, x), Fx::from_int(20));
        assert_eq!(probe.support_sample(x, x).validity, Validity::Moving);
        let probe = std::cell::RefCell::new(probe);
        assert_eq!(
            probe.sample(x, Fx::from_int(16), x).validity,
            Validity::Supported,
            "an overhead piece cannot remove terrain contact"
        );
        assert_eq!(probe.sample(x, Fx::from_int(20), x).validity, Validity::Moving);
        let canopy = Piece {
            source: SupportRef {
                kind: 1,
                id: 9,
                content: 1,
                pose: 2,
            },
            position: [Fx::from_ratio(129, 2), Fx::from_int(90), Fx::from_ratio(129, 2)],
            low: [Fx::from_int(64), Fx::from_int(88), Fx::from_int(64)],
            high: [Fx::from_int(65), Fx::from_int(92), Fx::from_int(65)],
            moving: true,
            stable: false,
            ..p
        };
        let mixed = Rubble::new().with_sources(Sources::new(vec![
            Piece {
                moving: true,
                stable: false,
                ..p
            },
            canopy,
        ]));
        let mut bounded = Probe::new(&world).with_rubble(&mixed);
        assert_eq!(
            bounded.foot_floor_below(x, x, Fx::from_int(48)),
            Fx::from_int(20),
            "low moving rubble still obstructs the foot while overhead falling canopy is ignored"
        );
        assert_eq!(bounded.foot_floor(x, x), Fx::from_int(91));
    }
    #[test]
    fn support_sparse_source_index_excludes_ten_thousand_remote_fragments() {
        let p = piece();
        let mut pieces = vec![p.clone()];
        for i in 0..10_000 {
            let mut far = p.clone();
            far.source.id = 100 + i;
            let dx = Fx::from_int(1024 + (i % 10) as i32 * 4);
            let dz = Fx::from_int(1024 + (i / 10 % 10) as i32 * 4);
            for coords in [&mut far.position, &mut far.low, &mut far.high] {
                coords[0] = coords[0].add(dx);
                coords[2] = coords[2].add(dz);
            }
            pieces.push(far);
        }
        let sources = Sources::new(pieces);
        assert!(
            sources.static_pages.values().all(|page| !page.has_ray_bins()),
            "distant pages must keep lazy OnceLock<RayBins> unbuilt until queried"
        );
        let at = Fx::from_ratio(129, 2);
        assert_eq!(sources.at(at, at).count(), 1);
        assert!(
            sources
                .static_pages
                .iter()
                .filter(|(&k, _)| k != [2, 2])
                .all(|(_, page)| !page.has_ray_bins()),
            "querying one page must not build RayBins on untouched remote pages"
        );
        let mut dirty = Changed::default();
        sources.changes(&sources, &mut dirty);
        assert!(dirty.is_empty());
        let world = voxel::World::new(128, 64, 128, 4096, Box::new(Ground));
        let rubble = Rubble::from_sorted(vec![([64, 64], 20)]).with_sources(sources);
        let mut probe = Probe::new(&world).with_rubble(&rubble);
        assert_eq!(probe.support_sample(at, at).source.id, 7);
    }
    #[test]
    fn support_sample_cell_and_foot_floor_cell_distinguish_clean_and_occupied_columns() {
        let world = voxel::World::new(128, 64, 128, 4096, Box::new(Ground));
        let mut half = piece();
        half.moving = true;
        half.stable = false;
        half.position = [Fx::from_ratio(257, 4), Fx::from_ratio(39, 2), Fx::from_ratio(257, 4)];
        half.low = [Fx::from_int(64), Fx::from_int(19), Fx::from_int(64)];
        half.high = [Fx::from_ratio(129, 2), Fx::from_int(20), Fx::from_ratio(129, 2)];
        let rubble = Rubble::new().with_sources(Sources::new(vec![half]));
        let mut probe = Probe::new(&world).with_rubble(&rubble);
        let clean_x = Fx::from_ratio(133, 2);
        assert_eq!(
            probe.foot_floor_cell(clean_x, clean_x, Fx::from_int(48)),
            (Fx::from_int(16), true)
        );
        let (clean_sample, clean_flag) =
            probe.support_sample_cell(clean_x, Fx::from_int(16), clean_x);
        assert!(clean_flag && clean_sample.validity == Validity::Supported);
        let hit_x = Fx::from_ratio(257, 4);
        let miss_x = Fx::from_ratio(259, 4);
        assert_eq!(
            probe.foot_floor_cell(hit_x, hit_x, Fx::from_int(48)),
            (Fx::from_int(20), false)
        );
        assert_eq!(
            probe.foot_floor_cell(miss_x, miss_x, Fx::from_int(48)),
            (Fx::from_int(16), false)
        );
        assert_eq!(
            probe.support_sample_cell(hit_x, Fx::from_int(20), hit_x).0.validity,
            Validity::Moving
        );
        assert_eq!(
            probe.support_sample_cell(miss_x, Fx::from_int(16), miss_x).0.validity,
            Validity::Supported
        );
    }

    #[test]
    fn cell_queries_preserve_exact_samples_and_only_mark_invariant_columns_clean() {
        let world = voxel::World::new(128, 64, 128, 4096, Box::new(Ground));
        for stable in [false, true] {
            for moving in [false, true] {
                let mut half = piece();
                half.stable = stable;
                half.moving = moving;
                half.position =
                    [Fx::from_ratio(257, 4), Fx::from_ratio(39, 2), Fx::from_ratio(257, 4)];
                half.low = [Fx::from_int(64), Fx::from_int(19), Fx::from_int(64)];
                half.high = [Fx::from_ratio(129, 2), Fx::from_int(20), Fx::from_ratio(129, 2)];
                let rubble = Rubble::new().with_sources(Sources::new(vec![half]));
                let ordered: Vec<_> = rubble.3.ordered_all_iter().cloned().collect();
                let mut actual = Probe::new(&world).with_rubble(&rubble);
                let mut reference = Probe::new(&world).with_rubble(&rubble);
                for cell in [-1, 0, 63, 64, 65, 127, 128] {
                    for fraction in [0, 1, 3] {
                        for y in [0, 16, 19, 20, 48] {
                            let x = Fx::from_int(cell).add(Fx::from_ratio(fraction, 4));
                            let z = x;
                            let (sample, clean) =
                                actual.support_sample_cell(x, Fx::from_int(y), z);
                            assert_eq!(
                                sample,
                                reference.support_sample_at(x, z, Some(Fx::from_int(y)))
                            );
                            if clean {
                                for (sub, other_y) in [(1, 0), (7, 48)] {
                                    let other = Fx::from_int(cell).add(Fx::from_ratio(sub, 8));
                                    assert_eq!(
                                        sample,
                                        reference.support_sample_at(
                                            other,
                                            other,
                                            Some(Fx::from_int(other_y))
                                        ),
                                        "clean column must be invariant"
                                    );
                                }
                            }
                            for ceiling in [18, 19, 20, 48] {
                                let ceiling = Fx::from_int(ceiling);
                                let base = Fx::from_int(reference.floor(cell, cell));
                                let expected = ordered
                                    .iter()
                                    .filter(|p| !p.stable && p.low[1] < ceiling)
                                    .filter_map(|p| p.top(x, z))
                                    .map(|top| {
                                        Fx::from_int(
                                            top.to_int_trunc()
                                                + i32::from(top.raw() & 0xffff_ffff != 0),
                                        )
                                    })
                                    .fold(base, Fx::max);
                                assert_eq!(
                                    actual.foot_floor_cell(x, z, ceiling).0,
                                    expected,
                                    "full piece scan reference"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn oracle_split_sources_arc_cow_tie_breaking_ray_bins_and_save_baseline_parity() {
        let world = voxel::World::new(128, 64, 128, 4096, Box::new(Ground));
        // Build >32 static pieces on page [2, 2] (64..96) so `OnceLock<RayBins>` activates,
        // plus static pieces on page [0, 0] (0..32), plus mixed `!stable` pieces:
        // - resting-unsupported (`stable: false, moving: false`) at id=200 & id=500
        // - flying (`stable: false, moving: true`) at id=300
        // competing at equal height `y=20` with `stable: true` at id=50!
        let mut all = Vec::new();
        for i in 0..40u64 {
            let mut p = piece();
            p.source.id = 10 + i;
            let x = 64 + (i % 8) as i32;
            let z = 64 + (i / 8) as i32;
            p.position = [
                Fx::from_int(x).add(Fx::from_ratio(1, 2)),
                Fx::from_ratio(39, 2),
                Fx::from_int(z).add(Fx::from_ratio(1, 2)),
            ];
            p.low = [Fx::from_int(x), Fx::from_int(19), Fx::from_int(z)];
            p.high = [Fx::from_int(x + 1), Fx::from_int(20), Fx::from_int(z + 1)];
            all.push(p);
        }
        // Multi-page static piece crossing [0, 0] and [1, 0] (x = 30..34).
        let mut bridge = piece();
        bridge.source.id = 5;
        bridge.position = [Fx::from_int(32), Fx::from_ratio(39, 2), Fx::from_int(10)];
        bridge.low = [Fx::from_int(30), Fx::from_int(19), Fx::from_int(9)];
        bridge.high = [Fx::from_int(34), Fx::from_int(20), Fx::from_int(11)];
        all.push(bridge.clone());

        // Equal-height tie-break test at (64.5, 64.5):
        // id=10 is `stable: true` (`y=20`), id=200 is `stable: false, moving: false` (`y=20`),
        // id=300 is `stable: false, moving: true` (`y=20`).
        // Lowest `!stable` id (200, Validity::Unsupported) MUST beat BOTH id=10 (`stable`) AND id=300 (`moving`)!
        let mut unsup = piece();
        unsup.source.id = 200;
        unsup.stable = false;
        unsup.moving = false;
        let mut fly = piece();
        fly.source.id = 300;
        fly.stable = false;
        fly.moving = true;
        all.push(unsup.clone());
        all.push(fly.clone());

        let s0 = Sources::new(all.clone());
        let mut columns = vec![([64, 64], 20)];
        for i in 0..40u64 {
            let c = [64 + (i % 8) as i32, 64 + (i / 8) as i32];
            if c != [64, 64] {
                columns.push((c, 20));
            }
        }
        columns.sort();
        let r0 = Rubble::from_sorted(columns.clone()).with_sources(s0.clone());
        let mut p0 = Probe::new(&world).with_rubble(&r0);
        let q = Fx::from_ratio(129, 2);
        let sample = p0.support_sample(q, q);
        assert_eq!(
            (sample.source.id, sample.validity, sample.height),
            (200, Validity::Unsupported, Fx::from_int(20)),
            "!stable lowest-id (200) must win tie over stable (10) and higher-id flying (300)"
        );
        // At (64.5, 64.5), `unsup` (`!stable`) wins without needing `static_pages`!
        assert!(!s0.static_pages_map()[&[2, 2]].has_ray_bins());
        // Querying adjacent pure-static cell (65.5, 64.5) triggers `RayBins` on page [2, 2]:
        let s_adj = p0.support_sample(Fx::from_ratio(131, 2), q);
        assert_eq!(
            (s_adj.source.id, s_adj.validity, s_adj.height),
            (11, Validity::Supported, Fx::from_int(20))
        );
        assert!(s0.static_pages_map()[&[2, 2]].has_ray_bins());

        // Incremental update: remove `bridge` (id=5 on [0,0]..[1,0]), add new static id=6 on [0,0],
        // and swap dynamic tie order so flying id=150 beats unsupported id=200!
        let mut s_add = piece();
        s_add.source.id = 6;
        s_add.position = [Fx::from_int(8), Fx::from_ratio(39, 2), Fx::from_int(8)];
        s_add.low = [Fx::from_int(7), Fx::from_int(19), Fx::from_int(7)];
        s_add.high = [Fx::from_int(9), Fx::from_int(20), Fx::from_int(9)];
        let mut fly_early = fly.clone();
        fly_early.source.id = 150;
        let (b_lo, b_hi) = bridge.page_bounds();
        let s1_inc = s0.update_incremental(
            1,
            &[(bridge.source.id, b_lo, b_hi)],
            vec![s_add.clone()],
            vec![fly_early.clone(), unsup.clone()],
        );
        // Untouched page [2, 2] MUST preserve exact Arc pointer AND prebuilt OnceLock<RayBins>!
        assert!(Arc::ptr_eq(
            &s0.static_pages_map()[&[2, 2]],
            &s1_inc.static_pages_map()[&[2, 2]]
        ));
        assert!(s1_inc.static_pages_map()[&[2, 2]].has_ray_bins());

        // Build full reference `s1_ref` from flat `Vec<Piece>` and assert 100% equivalence!
        let mut expected_pieces: Vec<Piece> = all
            .into_iter()
            .filter(|p| p.source.id != 5 && p.stable)
            .collect();
        expected_pieces.push(s_add);
        expected_pieces.push(fly_early);
        expected_pieces.push(unsup);
        let s1_ref = Sources::new(expected_pieces.clone());
        assert_eq!(s1_inc, s1_ref);

        // Byte-for-byte `save_baseline` equality (including expected flat manual encoding)!
        let mut blob_inc = fx::blob::Blob::new();
        let mut blob_ref = fx::blob::Blob::new();
        let mut blob_manual = fx::blob::Blob::new();
        s1_inc.save_baseline(&mut blob_inc);
        s1_ref.save_baseline(&mut blob_ref);
        expected_pieces.sort_by_key(|p| p.source.id);
        blob_manual.bool(true);
        blob_manual.u32(expected_pieces.len() as u32);
        for p in &expected_pieces {
            save_piece(&mut blob_manual, p);
        }
        assert_eq!(blob_inc.v, blob_ref.v);
        assert_eq!(blob_inc.v, blob_manual.v, "save_baseline must be byte-identical to flat sorted Vec<Piece>");

        let mut dirty_inc = Changed::default();
        let mut dirty_ref = Changed::default();
        s0.changes(&s1_inc, &mut dirty_inc);
        s0.changes(&s1_ref, &mut dirty_ref);
        assert_eq!(dirty_inc, dirty_ref);

        let r1_inc = Rubble::from_sorted(columns.clone()).with_sources(s1_inc.clone());
        let r1_ref = Rubble::from_sorted(columns).with_sources(s1_ref.clone());
        let mut p_inc = Probe::new(&world).with_rubble(&r1_inc);
        let mut p_ref = Probe::new(&world).with_rubble(&r1_ref);
        assert_eq!(p_inc.support_sample(q, q).source.id, 150);
        assert_eq!(p_inc.support_sample(q, q).validity, Validity::Moving);
        for x_i in [7, 8, 31, 33, 64, 65, 66] {
            for z_i in [7, 10, 64, 65] {
                let x = Fx::from_int(x_i).add(Fx::from_ratio(1, 2));
                let z = Fx::from_int(z_i).add(Fx::from_ratio(1, 2));
                assert_eq!(p_inc.support_sample(x, z), p_ref.support_sample(x, z));
                assert_eq!(
                    p_inc.support_sample_cell(x, Fx::from_int(20), z),
                    p_ref.support_sample_cell(x, Fx::from_int(20), z)
                );
                assert_eq!(
                    p_inc.foot_floor_cell(x, z, Fx::from_int(48)),
                    p_ref.foot_floor_cell(x, z, Fx::from_int(48))
                );
            }
        }
        for p in &expected_pieces {
            assert_eq!(s1_inc.validity(p.source), s1_ref.validity(p.source));
        }
        assert_eq!(s1_inc.validity(bridge.source), Validity::Removed);
    }

    #[test]
    fn negative_fractional_piece_pages_and_ceiling_match_static_and_dynamic_queries() {
        let mut neg_static = piece();
        neg_static.source.id = 42;
        neg_static.position = [
            Fx::from_ratio(-1, 2),
            Fx::from_ratio(1, 2),
            Fx::from_ratio(-1, 2),
        ];
        neg_static.low = [
            Fx::from_ratio(-3, 4),
            Fx::ZERO,
            Fx::from_ratio(-3, 4),
        ];
        neg_static.high = [
            Fx::from_ratio(-1, 4),
            Fx::from_ratio(1, 2),
            Fx::from_ratio(-1, 4),
        ];
        neg_static.stable = true;
        neg_static.moving = false;
        assert_eq!(neg_static.pages(), ([-1, -1], [-1, -1]));

        let mut neg_dyn = neg_static.clone();
        neg_dyn.source.id = 43;
        neg_dyn.stable = false;
        neg_dyn.moving = true;

        let sources = Sources::new(vec![neg_static, neg_dyn]);
        assert!(sources.static_pages_map().contains_key(&[-1, -1]));
        let mut cursor = PageCursor::default();
        let x = Fx::from_ratio(-1, 2);
        assert_eq!(sources.static_at_cached(x, x, &mut cursor).count(), 1);
        assert_eq!(sources.dynamic_at_cached(x, x, &mut cursor).count(), 1);
        assert_eq!(ceil_fx(Fx::from_ratio(-1, 4)), Fx::ZERO);
        assert_eq!(ceil_fx(Fx::from_int(-1)), Fx::from_int(-1));
        assert_eq!(ceil_fx(Fx::from_ratio(5, 2)), Fx::from_int(3));
    }
}
