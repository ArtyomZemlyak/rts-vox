//! Мир: двухслойный, с очередью правок и битовым объёмом занятости.
//!
//! **Два слоя** (`docs/04-world.md`): процедурный — мир восстанавливается
//! из сида — плюс слой изменённых чанков. Нетронутый чанк не хранится
//! вовсе: его материал спрашивается у генератора. Материализуется чанк
//! при первой же правке.
//!
//! **Генератор входит трейтом, а не зависимостью.** `worldgen` зависит
//! от `voxel`, значит обратно нельзя; трейт разворачивает стрелку
//! и заодно позволяет сцене подставить свой рельеф.
//!
//! **Битовый объём обновляется списком правок, а не пересборкой**
//! (ADR-061). Пересборка чанка обходом байт стоит около ста микросекунд
//! и в сто раз перекрывает инкрементальный ремеш, который она обслуживает.
//!
//! **Очередь правок с потолком** (ADR-013, ADR-045). Потолок считает
//! **затронутые воксели**, в любом масштабе: он защищает тик, а не
//! экономику. Очередь детерминирована — FIFO, дренаж строго по порядку.

use std::sync::Arc;

#[path = "columns.rs"]
pub mod columns;
#[path = "occupancy.rs"]
mod occupancy;
use occupancy::Occupancy;
#[path = "navigation_floor.rs"]
mod navigation_floor;
#[cfg(test)]
#[path = "world_material_tests.rs"]
mod material_tests;
#[cfg(test)]
#[path = "world_reset_tests.rs"]
mod reset_tests;
#[path = "snapshot.rs"]
pub mod snapshot;

use crate::store::{Mat, Paletted, AIR, CS};

/// Никто не заказывал: обвал, запекание приземлившегося тела, воронка
/// от попадания. Экономика такую правку в чей-то бак не начисляет.
pub const NOBODY: u32 = u32::MAX;

/// Правка: воксель и материал, который в нём оказался.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Edit {
    pub x: u32,
    pub y: u32,
    pub z: u32,
    /// Материал **после** правки. `AIR` — снятие.
    pub mat: Mat,
    /// Кто заказал правку: слот юнита либо [`NOBODY`].
    ///
    /// Нужно экономике, и только ей: выкопанное начисляется тому, кто
    /// копал, а распылённое воронкой уходит в объявленный сток
    /// (`docs/07-economy.md`). Без этого поля начисление пришлось бы
    /// делать по соседству правки с копателем, то есть угадывать.
    ///
    /// В хеш **не входит**: хеш сводит то, что стало с миром, а не
    /// того, кто об этом попросил. Начисленная материя в хеш входит
    /// отдельно и своей величиной.
    pub by: u32,
}

/// Reserved for a colony's conditional removal, separate from debris and rail edits.
pub const COLONY_DIG_PREFIX: u32 = 0xfff7_0000;
pub const COMPARE_IF_PREFIX: u32 = 0xfffe_0000;
pub const PULVERIZE_IF_PREFIX: u32 = 0xfffa_0000;
pub const LEGACY_BODY_SOURCE_BY: u32 = 0xfff9_0000;
pub const RESERVED_BY_MASK: u32 = 0xffff_0000;

impl Edit {
    /// Unowned conditional edit. The reserved requester range encodes the
    /// expected material, preserving the existing fixed-width edit wire format.
    /// Unit requester IDs must stay below the reserved requester prefixes.
    pub fn dig_if(x: u32, y: u32, z: u32, expected: Mat) -> Edit {
        Edit {
            x,
            y,
            z,
            mat: AIR,
            by: COMPARE_IF_PREFIX | expected as u32,
        }
    }

    /// Unclaimed conditional pulverize/vaporize removal (`Sink::Pulverised`).
    pub fn pulverize_if(x: u32, y: u32, z: u32, expected: Mat) -> Edit {
        Edit {
            x,
            y,
            z,
            mat: AIR,
            by: PULVERIZE_IF_PREFIX | expected as u32,
        }
    }

    #[inline]
    pub fn is_pulverize(self) -> bool {
        self.by & RESERVED_BY_MASK == PULVERIZE_IF_PREFIX
    }

    #[inline]
    pub fn expected_material(self) -> Option<Mat> {
        matches!(
            self.by & RESERVED_BY_MASK,
            COMPARE_IF_PREFIX | PULVERIZE_IF_PREFIX | COLONY_DIG_PREFIX
        )
        .then_some(self.by as Mat)
    }

    /// Replace only the material that was observed by the producer.
    pub fn replace_if(x: u32, y: u32, z: u32, expected: Mat, mat: Mat) -> Edit {
        Edit {
            x,
            y,
            z,
            mat,
            by: COMPARE_IF_PREFIX | expected as u32,
        }
    }

    /// Снятие воксела без заказчика — обвал, воронка, оснастка теста.
    pub fn dig(x: u32, y: u32, z: u32) -> Edit {
        Edit {
            x,
            y,
            z,
            mat: AIR,
            by: NOBODY,
        }
    }

    /// Укладка материала без заказчика.
    pub fn put(x: u32, y: u32, z: u32, mat: Mat) -> Edit {
        Edit {
            x,
            y,
            z,
            mat,
            by: NOBODY,
        }
    }
}

/// Процедурный слой. Обязан быть чистой функцией от координат: значение
/// не зависит ни от порядка обхода, ни от того, что уже посчитано.
/// Источник материала для нетронутого мира.
///
/// `Send + Sync` обязательны: фаза, читающая мир, делится на потоки,
/// а нетронутый чанк она берёт у генератора. Требование стоит здесь,
/// а не у вызывающего, чтобы не выяснилось на первой параллельной
/// фазе, что весь мир не переносится между потоками (ADR-125).
pub trait Generator: Send + Sync {
    fn material(&self, x: u32, y: u32, z: u32) -> Mat;

    /// Optional exact certificate for a nonempty half-open box. None means
    /// unknown; Some must equal every point query in the box.
    fn uniform_box(&self, _min: [u32; 3], _max: [u32; 3]) -> Option<Mat> {
        None
    }

    /// A pristine, full chunk about to become editable. Implementations may
    /// do more work to certify it here than in a per-query uniform_box.
    /// Must be bit-exact for the entire half-open box, or return None.
    fn uniform_chunk(&self, min: [u32; 3], max: [u32; 3]) -> Option<Mat> {
        self.uniform_box(min, max)
    }

    /// Optional conservative material set for a nonempty half-open box.
    /// Every point material must occur in the set; extra IDs are permitted.
    /// Unknown generators keep the exact ordinary reader via None.
    fn material_candidates(&self, _min: [u32; 3], _max: [u32; 3]) -> Option<Vec<Mat>> {
        None
    }

    /// Pristine earth surface, excluding buildings and vegetation. Optional
    /// pure metadata for bounded blast confinement; it does not replace solids.
    fn soil_height(&self, _x: u32, _z: u32) -> Option<u32> {
        None
    }

    /// Performance hint for readers that can use either exact points or
    /// columns. Opt in when column() shares expensive X/Z preparation;
    /// the default scalar implementation gains nothing by also reading air.
    /// This affects query packing only, never the returned materials.
    fn batches_columns(&self) -> bool {
        false
    }

    /// As in column(), but the suffix after the returned length is
    /// guaranteed AIR. That suffix may still contain a previous column.
    /// Paged builders need only the written prefix, including any holes.
    fn column_prefix(&self, x: u32, z: u32, y0: u32, out: &mut [Mat]) -> usize {
        self.column(x, z, y0, out);
        out.len()
    }

    /// Отрезок колонки разом. По умолчанию — повоксельный обход, чтобы
    /// простой генератор оставался в одну строку; настоящий генератор
    /// обязан её переопределить и вынести всё, что зависит только от
    /// `(x, z)`, наружу цикла (ADR-114).
    /// Переопределение обязано совпадать с `material`, включая AIR:
    /// из этих колонок строится точная карта занятости мира.
    fn column(&self, x: u32, z: u32, y0: u32, out: &mut [Mat]) {
        for (i, o) in out.iter_mut().enumerate() {
            *o = self.material(x, y0 + i as u32, z);
        }
    }
}

/// Queued removals counted per voxel (ADR-683): a dense table per chunk,
/// held only while the chunk has a removal queued. A count, not a flag:
/// legacy queues may hold one cell twice. Derived from the queues; never
/// saved or hashed. A salvo queues tens of thousands of digs a tick, and
/// a count in place costs no search.
#[derive(Clone, Default)]
struct PendingDigs {
    chunks: Vec<Option<Box<[u32]>>>,
    totals: Vec<u32>,
    epochs: Vec<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct CompactPendingEdit {
    mat: Mat,
    expected: Option<Mat>,
}
impl CompactPendingEdit {
    #[inline]
    fn apply(self, cur: Mat) -> Mat {
        if self.expected.is_none_or(|expected| expected == cur) {
            self.mat
        } else {
            cur
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct PendingRun {
    edit: CompactPendingEdit,
    count: u32,
}

/// Direct-indexed `u16` material map with an 8-entry inline fast path (0 heap
/// allocations for typical cells) that promotes once to a fixed `256 x 256`
/// two-level page table with O(1) epoch-based `clear()` and zero rehashing.
#[derive(Clone)]
struct PagedMatMap<V: Copy> {
    epoch: u64,
    dir: [Option<Box<[(u64, V); 256]>>; 256],
}
trait RetireMatMap: Copy + Default {
    fn retire_paged_map(map: Box<PagedMatMap<Self>>, trash: &mut PageTrash);
}
impl RetireMatMap for Mat {
    #[inline]
    fn retire_paged_map(map: Box<PagedMatMap<Self>>, trash: &mut PageTrash) {
        trash.push_item(TrashItem::MatMap { cursor: 0, map });
    }
}
impl RetireMatMap for u32 {
    #[inline]
    fn retire_paged_map(map: Box<PagedMatMap<Self>>, trash: &mut PageTrash) {
        trash.push_item(TrashItem::ClassMap { cursor: 0, map });
    }
}
#[derive(Clone)]
struct MatTable<V: RetireMatMap> {
    small: [(Mat, V); 8],
    small_len: u8,
    paged: Option<Box<PagedMatMap<V>>>,
}
impl<V: RetireMatMap> Default for MatTable<V> {
    fn default() -> Self {
        Self {
            small: [(0, V::default()); 8],
            small_len: 0,
            paged: None,
        }
    }
}
impl<V: RetireMatMap> MatTable<V> {
    #[inline]
    fn get(&self, k: Mat) -> Option<V> {
        if let Some(p) = &self.paged {
            let leaf = p.dir[(k >> 8) as usize].as_ref()?;
            let (ep, v) = leaf[(k & 255) as usize];
            (ep == p.epoch).then_some(v)
        } else {
            for i in 0..self.small_len as usize {
                if self.small[i].0 == k {
                    return Some(self.small[i].1);
                }
            }
            None
        }
    }
    #[inline]
    fn contains_key(&self, k: Mat) -> bool {
        self.get(k).is_some()
    }
    #[inline]
    fn insert(&mut self, k: Mat, v: V) {
        if self.paged.is_none() {
            let n = self.small_len as usize;
            for i in 0..n {
                if self.small[i].0 == k {
                    self.small[i].1 = v;
                    return;
                }
            }
            if n < 8 {
                self.small[n] = (k, v);
                self.small_len += 1;
                return;
            }
            let mut p = Box::new(PagedMatMap {
                epoch: 1,
                dir: std::array::from_fn(|_| None),
            });
            for i in 0..8 {
                let (sk, sv) = self.small[i];
                let leaf = p.dir[(sk >> 8) as usize]
                    .get_or_insert_with(|| Box::new([(0u64, V::default()); 256]));
                leaf[(sk & 255) as usize] = (1, sv);
            }
            self.small_len = 0;
            self.paged = Some(p);
        }
        let p = self.paged.as_mut().unwrap();
        let leaf = p.dir[(k >> 8) as usize]
            .get_or_insert_with(|| Box::new([(0u64, V::default()); 256]));
        leaf[(k & 255) as usize] = (p.epoch, v);
    }
    #[inline]
    fn remove(&mut self, k: Mat) -> Option<V> {
        if let Some(p) = &mut self.paged {
            let leaf = p.dir[(k >> 8) as usize].as_mut()?;
            let slot = &mut leaf[(k & 255) as usize];
            if slot.0 == p.epoch {
                slot.0 = 0;
                Some(slot.1)
            } else {
                None
            }
        } else {
            let n = self.small_len as usize;
            for i in 0..n {
                if self.small[i].0 == k {
                    let old = self.small[i].1;
                    self.small[i] = self.small[n - 1];
                    self.small_len -= 1;
                    return Some(old);
                }
            }
            None
        }
    }
    #[inline]
    fn clear(&mut self, trash: &mut PageTrash) {
        self.small_len = 0;
        if let Some(p) = &mut self.paged {
            p.epoch = p.epoch.wrapping_add(1);
            if p.epoch == 0 {
                if let Some(old) = self.paged.take() {
                    V::retire_paged_map(old, trash);
                }
            }
        }
    }
    #[inline]
    fn retire_into(&mut self, trash: &mut PageTrash) {
        self.small_len = 0;
        if let Some(old) = self.paged.take() {
            V::retire_paged_map(old, trash);
        }
    }
}

/// Fixed-radix 64-way paged stack (`64^5 = 1,073,741,824` capacity) providing
/// worst-case O(1) `push`, `pop`, and random-access `get` without ever
/// reallocating or copying existing elements.
#[derive(Clone)]
struct StackLeaf<T: Copy>([T; 64]);
#[derive(Clone)]
struct StackL1<T: Copy>([Option<Box<StackLeaf<T>>>; 64]);
#[derive(Clone)]
struct StackL2<T: Copy>([Option<Box<StackL1<T>>>; 64]);
#[derive(Clone)]
struct StackL3<T: Copy>([Option<Box<StackL2<T>>>; 64]);
#[derive(Clone)]
struct StackL4<T: Copy>([Option<Box<StackL3<T>>>; 64]);

trait RetireStackPage: Copy + Default {
    fn retire_leaf(leaf: Box<StackLeaf<Self>>, trash: &mut PageTrash);
    fn retire_stack(stack: PagedStack<Self>, trash: &mut PageTrash);
}
impl RetireStackPage for (CompactPendingEdit, FrontUndo) {
    #[inline]
    fn retire_leaf(leaf: Box<StackLeaf<Self>>, trash: &mut PageTrash) {
        trash.push_item(TrashItem::EditLeaf(Some(leaf)));
    }
    #[inline]
    fn retire_stack(stack: PagedStack<Self>, trash: &mut PageTrash) {
        if stack.has_allocated_pages() {
            trash.push_item(TrashItem::EditStack(stack));
        }
    }
}
impl RetireStackPage for CompactPendingEdit {
    #[inline]
    fn retire_leaf(leaf: Box<StackLeaf<Self>>, trash: &mut PageTrash) {
        trash.push_item(TrashItem::RawEditLeaf(Some(leaf)));
    }
    #[inline]
    fn retire_stack(stack: PagedStack<Self>, trash: &mut PageTrash) {
        if stack.has_allocated_pages() {
            trash.push_item(TrashItem::RawEditStack(stack));
        }
    }
}
impl RetireStackPage for PendingRun {
    #[inline]
    fn retire_leaf(leaf: Box<StackLeaf<Self>>, trash: &mut PageTrash) {
        trash.push_item(TrashItem::RunLeaf(Some(leaf)));
    }
    #[inline]
    fn retire_stack(stack: PagedStack<Self>, trash: &mut PageTrash) {
        if stack.has_allocated_pages() {
            trash.push_item(TrashItem::RunStack(stack));
        }
    }
}

#[derive(Clone)]
struct PagedStack<T: RetireStackPage> {
    len: usize,
    root: Option<Box<StackL4<T>>>,
    spare_leaf: Option<Box<StackLeaf<T>>>,
}
impl<T: RetireStackPage> Default for PagedStack<T> {
    fn default() -> Self {
        Self {
            len: 0,
            root: None,
            spare_leaf: None,
        }
    }
}
impl<T: RetireStackPage> PagedStack<T> {
    #[inline]
    fn len(&self) -> usize {
        self.len
    }
    #[inline]
    fn is_empty(&self) -> bool {
        self.len == 0
    }
    #[inline]
    fn get(&self, i: usize) -> T {
        debug_assert!(i < self.len);
        let l4 = self.root.as_ref().unwrap();
        let l3 = l4.0[(i >> 24) & 63].as_ref().unwrap();
        let l2 = l3.0[(i >> 18) & 63].as_ref().unwrap();
        let l1 = l2.0[(i >> 12) & 63].as_ref().unwrap();
        let leaf = l1.0[(i >> 6) & 63].as_ref().unwrap();
        leaf.0[i & 63]
    }
    #[inline]
    fn get_mut(&mut self, i: usize) -> &mut T {
        debug_assert!(i < self.len);
        let l4 = self.root.as_mut().unwrap();
        let l3 = l4.0[(i >> 24) & 63].as_mut().unwrap();
        let l2 = l3.0[(i >> 18) & 63].as_mut().unwrap();
        let l1 = l2.0[(i >> 12) & 63].as_mut().unwrap();
        let leaf = l1.0[(i >> 6) & 63].as_mut().unwrap();
        &mut leaf.0[i & 63]
    }
    #[inline]
    fn push(&mut self, val: T) {
        let i = self.len;
        assert!(i < (1usize << 30), "per-cell edit stack capacity exceeded");
        let l4 = self
            .root
            .get_or_insert_with(|| Box::new(StackL4(std::array::from_fn(|_| None))));
        let l3 = l4.0[(i >> 24) & 63]
            .get_or_insert_with(|| Box::new(StackL3(std::array::from_fn(|_| None))));
        let l2 = l3.0[(i >> 18) & 63]
            .get_or_insert_with(|| Box::new(StackL2(std::array::from_fn(|_| None))));
        let l1 = l2.0[(i >> 12) & 63]
            .get_or_insert_with(|| Box::new(StackL1(std::array::from_fn(|_| None))));
        let leaf = l1.0[(i >> 6) & 63].get_or_insert_with(|| {
            self.spare_leaf
                .take()
                .unwrap_or_else(|| Box::new(StackLeaf([T::default(); 64])))
        });
        leaf.0[i & 63] = val;
        self.len = i + 1;
    }
    #[inline]
    fn pop(&mut self, trash: &mut PageTrash) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        self.len -= 1;
        let i = self.len;
        let (i4, i3, i2, i1, i0) = (
            (i >> 24) & 63,
            (i >> 18) & 63,
            (i >> 12) & 63,
            (i >> 6) & 63,
            i & 63,
        );
        let l4 = self.root.as_mut().unwrap();
        let l3 = l4.0[i4].as_mut().unwrap();
        let l2 = l3.0[i3].as_mut().unwrap();
        let l1 = l2.0[i2].as_mut().unwrap();
        let val = l1.0[i1].as_ref().unwrap().0[i0];
        if i0 == 0 {
            if let Some(leaf) = l1.0[i1].take() {
                if let Some(old_spare) = self.spare_leaf.replace(leaf) {
                    T::retire_leaf(old_spare, trash);
                }
            }
            if i1 == 0 {
                l2.0[i2] = None;
                if i2 == 0 {
                    l3.0[i3] = None;
                    if i3 == 0 {
                        l4.0[i4] = None;
                        if i4 == 0 {
                            self.root = None;
                        }
                    }
                }
            }
        }
        Some(val)
    }
    #[inline]
    fn has_allocated_pages(&self) -> bool {
        self.len > 0 || self.spare_leaf.is_some()
    }
    #[inline]
    fn retire_into(&mut self, trash: &mut PageTrash) {
        let taken = std::mem::take(self);
        T::retire_stack(taken, trash);
    }
    /// Drops at most one 64-element leaf page (and any newly emptied ancestor
    /// branch nodes above it) in worst-case O(1), returning `true` iff a leaf
    /// was reclaimed.
    #[inline]
    fn free_one_leaf(&mut self) -> bool {
        if self.spare_leaf.take().is_some() {
            return true;
        }
        if self.len == 0 {
            return false;
        }
        let last = self.len - 1;
        self.len = last & !63;
        let (i4, i3, i2, i1) = (
            (last >> 24) & 63,
            (last >> 18) & 63,
            (last >> 12) & 63,
            (last >> 6) & 63,
        );
        let l4 = self.root.as_mut().unwrap();
        let l3 = l4.0[i4].as_mut().unwrap();
        let l2 = l3.0[i3].as_mut().unwrap();
        let l1 = l2.0[i2].as_mut().unwrap();
        l1.0[i1] = None;
        if i1 == 0 {
            l2.0[i2] = None;
            if i2 == 0 {
                l3.0[i3] = None;
                if i3 == 0 {
                    l4.0[i4] = None;
                    if i4 == 0 {
                        self.root = None;
                    }
                }
            }
        }
        true
    }
}

#[inline]
fn step_reclaim_dir<P>(cursor: &mut u16, dir: &mut [Option<Box<P>>; 256]) -> (usize, bool) {
    let start = *cursor as usize;
    let end = (start + 64).min(256);
    for idx in start..end {
        if dir[idx].take().is_some() {
            *cursor = (idx + 1) as u16;
            return (1, *cursor >= 256);
        }
    }
    *cursor = end as u16;
    (0, *cursor >= 256)
}

#[derive(Clone)]
enum TrashItem {
    EditLeaf(Option<Box<StackLeaf<(CompactPendingEdit, FrontUndo)>>>),
    RawEditLeaf(Option<Box<StackLeaf<CompactPendingEdit>>>),
    RunLeaf(Option<Box<StackLeaf<PendingRun>>>),
    EditStack(PagedStack<(CompactPendingEdit, FrontUndo)>),
    RawEditStack(PagedStack<CompactPendingEdit>),
    RunStack(PagedStack<PendingRun>),
    MatMap {
        cursor: u16,
        map: Box<PagedMatMap<Mat>>,
    },
    ClassMap {
        cursor: u16,
        map: Box<PagedMatMap<u32>>,
    },
    BackNodeDir {
        cursor: u16,
        dir: Box<[Option<Box<[BackNode; 256]>>; 256]>,
    },
}
impl TrashItem {
    #[inline]
    fn step_one(&mut self) -> (usize, bool) {
        match self {
            Self::EditLeaf(leaf) => (usize::from(leaf.take().is_some()), true),
            Self::RawEditLeaf(leaf) => (usize::from(leaf.take().is_some()), true),
            Self::RunLeaf(leaf) => (usize::from(leaf.take().is_some()), true),
            Self::EditStack(s) => {
                let freed = usize::from(s.free_one_leaf());
                (freed, !s.has_allocated_pages())
            }
            Self::RawEditStack(s) => {
                let freed = usize::from(s.free_one_leaf());
                (freed, !s.has_allocated_pages())
            }
            Self::RunStack(s) => {
                let freed = usize::from(s.free_one_leaf());
                (freed, !s.has_allocated_pages())
            }
            Self::MatMap { cursor, map } => step_reclaim_dir(cursor, &mut map.dir),
            Self::ClassMap { cursor, map } => step_reclaim_dir(cursor, &mut map.dir),
            Self::BackNodeDir { cursor, dir } => step_reclaim_dir(cursor, dir),
        }
    }
}

#[derive(Clone)]
struct TrashNode {
    item: TrashItem,
    next: Option<Box<TrashNode>>,
}

/// World-level incremental page-retirement queue (0 heap bytes when empty)
/// draining retired [`PagedStack`] leaves, [`MatTable`] pages, and [`BackNodes`]
/// pages at a strict budget of at most 2 pages per pending-edit operation.
#[derive(Clone, Default)]
struct PageTrash {
    head: Option<Box<TrashNode>>,
    last_reclaimed: usize,
    max_reclaimed_per_op: usize,
    total_reclaimed: usize,
}
impl PageTrash {
    #[inline]
    fn push_item(&mut self, item: TrashItem) {
        self.head = Some(Box::new(TrashNode {
            item,
            next: self.head.take(),
        }));
    }
    #[inline]
    fn step(&mut self, page_budget: usize) {
        let mut reclaimed = 0usize;
        let max_units = page_budget.saturating_mul(4);
        let mut units = 0usize;
        while reclaimed < page_budget && units < max_units {
            let Some(node) = self.head.as_mut() else {
                break;
            };
            units += 1;
            let (freed, done) = node.item.step_one();
            reclaimed += freed;
            if done {
                self.head = node.next.take();
            }
        }
        self.last_reclaimed = reclaimed;
        if reclaimed > self.max_reclaimed_per_op {
            self.max_reclaimed_per_op = reclaimed;
        }
        self.total_reclaimed += reclaimed;
    }
}

#[derive(Clone, Copy, Default)]
enum FrontUndo {
    #[default]
    Noop,
    SetConst(Option<Mat>),
    MapEntry { key: Mat, prev: Option<Mat> },
}

/// Right-composition summary `G: Mat -> Mat` (`G' = G ∘ q`) for the front stack
/// of a two-stack FIFO edit queue, supporting worst-case O(1) `push_right`,
/// `undo`, and `eval` with zero hash-table rehashing.
#[derive(Clone, Default)]
struct FrontSummary {
    const_out: Option<Mat>,
    map: MatTable<Mat>,
}
impl FrontSummary {
    #[inline]
    fn eval(&self, x: Mat) -> Mat {
        if let Some(c) = self.const_out {
            c
        } else {
            self.map.get(x).unwrap_or(x)
        }
    }
    #[inline]
    fn push_right(&mut self, q: CompactPendingEdit) -> FrontUndo {
        match q.expected {
            None => {
                if self.const_out.is_some() {
                    FrontUndo::Noop
                } else {
                    let prev = self.const_out;
                    self.const_out = Some(self.eval(q.mat));
                    FrontUndo::SetConst(prev)
                }
            }
            Some(a) => {
                if self.const_out.is_some() || a == q.mat {
                    return FrontUndo::Noop;
                }
                let prev = self.map.get(a);
                let gb = self.eval(q.mat);
                if gb == a {
                    self.map.remove(a);
                } else {
                    self.map.insert(a, gb);
                }
                FrontUndo::MapEntry { key: a, prev }
            }
        }
    }
    #[inline]
    fn undo(&mut self, u: FrontUndo) {
        match u {
            FrontUndo::Noop => {}
            FrontUndo::SetConst(prev) => self.const_out = prev,
            FrontUndo::MapEntry { key, prev } => {
                if let Some(v) = prev {
                    self.map.insert(key, v);
                } else {
                    self.map.remove(key);
                }
            }
        }
    }
    #[inline]
    fn clear(&mut self, trash: &mut PageTrash) {
        self.const_out = None;
        self.map.clear(trash);
    }
    #[inline]
    fn retire_into(&mut self, trash: &mut PageTrash) {
        self.const_out = None;
        self.map.retire_into(trash);
    }
}

#[derive(Clone, Copy, Default)]
struct BackNode {
    parent: u32,
    size: u32,
    mat: Mat,
}

/// Paged `0..65536` node table for [`BackSummary`] (8-entry inline fast path +
/// `256 x 256` fixed page directory so union-find nodes never reallocate).
#[derive(Clone)]
struct BackNodes {
    len: u32,
    small: [BackNode; 8],
    paged: Option<Box<[Option<Box<[BackNode; 256]>>; 256]>>,
}
impl Default for BackNodes {
    fn default() -> Self {
        Self {
            len: 0,
            small: [BackNode::default(); 8],
            paged: None,
        }
    }
}
impl BackNodes {
    #[inline]
    fn get(&self, id: u32) -> BackNode {
        let idx = id as usize;
        debug_assert!(idx < self.len as usize);
        if let Some(dir) = &self.paged {
            dir[idx >> 8].as_ref().unwrap()[idx & 255]
        } else {
            self.small[idx]
        }
    }
    #[inline]
    fn get_mut(&mut self, id: u32) -> &mut BackNode {
        let idx = id as usize;
        debug_assert!(idx < self.len as usize);
        if let Some(dir) = &mut self.paged {
            &mut dir[idx >> 8].as_mut().unwrap()[idx & 255]
        } else {
            &mut self.small[idx]
        }
    }
    #[inline]
    fn push(&mut self, node: BackNode) -> u32 {
        let id = self.len;
        let idx = id as usize;
        assert!(idx < 65_536, "u16 material fiber classes cannot exceed 65536");
        if self.paged.is_none() {
            if idx < 8 {
                self.small[idx] = node;
                self.len = id + 1;
                return id;
            }
            let mut dir: Box<[Option<Box<[BackNode; 256]>>; 256]> =
                Box::new(std::array::from_fn(|_| None));
            let mut leaf = Box::new([BackNode::default(); 256]);
            leaf[..8].copy_from_slice(&self.small);
            dir[0] = Some(leaf);
            self.paged = Some(dir);
        }
        let dir = self.paged.as_mut().unwrap();
        let leaf = dir[idx >> 8].get_or_insert_with(|| Box::new([BackNode::default(); 256]));
        leaf[idx & 255] = node;
        self.len = id + 1;
        id
    }
    #[inline]
    fn clear(&mut self) {
        self.len = 0;
    }
    #[inline]
    fn retire_into(&mut self, trash: &mut PageTrash) {
        self.len = 0;
        if let Some(dir) = self.paged.take() {
            trash.push_item(TrashItem::BackNodeDir { cursor: 0, dir });
        }
    }
}

/// Left-composition summary `H: Mat -> Mat` (`H' = q ∘ H`) for the back stack
/// of a two-stack FIFO edit queue, using union-by-size over paged fiber classes
/// so `push_left` and `eval` run in worst-case O(1) with zero rehashing or `Vec` growth.
#[derive(Clone, Default)]
struct BackSummary {
    const_out: Option<Mat>,
    input_class: MatTable<u32>,
    output_class: MatTable<u32>,
    nodes: BackNodes,
}
impl BackSummary {
    #[inline]
    fn find_root(&self, mut c: u32) -> u32 {
        loop {
            let p = self.nodes.get(c).parent;
            if p == c {
                return c;
            }
            c = p;
        }
    }
    #[inline]
    fn ensure_output_class(&mut self, out: Mat) -> u32 {
        if let Some(c) = self.output_class.get(out) {
            return c;
        }
        let id = self.nodes.len;
        self.nodes.push(BackNode {
            parent: id,
            size: 0,
            mat: out,
        });
        self.output_class.insert(out, id);
        id
    }
    #[inline]
    fn eval(&self, x: Mat) -> Mat {
        if let Some(c) = self.const_out {
            return c;
        }
        let Some(c) = self.input_class.get(x) else {
            return x;
        };
        self.nodes.get(self.find_root(c)).mat
    }
    #[inline]
    fn push_left(&mut self, q: CompactPendingEdit, trash: &mut PageTrash) {
        match q.expected {
            None => {
                self.const_out = Some(q.mat);
                self.input_class.clear(trash);
                self.output_class.clear(trash);
                self.nodes.clear();
            }
            Some(a) => {
                if a == q.mat {
                    return;
                }
                if let Some(c) = self.const_out {
                    if c == a {
                        self.const_out = Some(q.mat);
                    }
                    return;
                }
                if !self.input_class.contains_key(a) {
                    let ca = self.ensure_output_class(a);
                    self.input_class.insert(a, ca);
                    self.nodes.get_mut(ca).size += 1;
                }
                let Some(ca) = self.output_class.remove(a) else {
                    return;
                };
                if let Some(cb) = self.output_class.get(q.mat) {
                    let sa = self.nodes.get(ca).size;
                    let sb = self.nodes.get(cb).size;
                    let (big, small) = if sa >= sb { (ca, cb) } else { (cb, ca) };
                    self.nodes.get_mut(small).parent = big;
                    let big_node = self.nodes.get_mut(big);
                    big_node.size = sa + sb;
                    big_node.mat = q.mat;
                    self.output_class.insert(q.mat, big);
                } else {
                    self.nodes.get_mut(ca).mat = q.mat;
                    self.output_class.insert(q.mat, ca);
                }
            }
        }
    }
    #[inline]
    fn clear(&mut self, trash: &mut PageTrash) {
        self.const_out = None;
        self.input_class.clear(trash);
        self.output_class.clear(trash);
        self.nodes.clear();
    }
    #[inline]
    fn retire_into(&mut self, trash: &mut PageTrash) {
        self.const_out = None;
        self.input_class.retire_into(trash);
        self.output_class.retire_into(trash);
        self.nodes.retire_into(trash);
    }
}

/// Incremental Hood-Melville background flip state backed by [`PagedStack`] and
/// [`MatTable`], guaranteeing every `push_back`, `pop_front`, and `eval` is
/// strict worst-case O(1) without rehashing, buffer reallocation, or synchronous
/// `O(backlog)` tree drops on rebuild swap.
#[derive(Clone)]
struct QueueRebuild {
    src_back: PagedStack<CompactPendingEdit>,
    frozen_back_sum: BackSummary,
    new_front: PagedStack<(CompactPendingEdit, FrontUndo)>,
    new_front_sum: FrontSummary,
    front_cursor: usize,
}
impl QueueRebuild {
    #[inline]
    fn retire_into(&mut self, trash: &mut PageTrash) {
        self.src_back.retire_into(trash);
        self.frozen_back_sum.retire_into(trash);
        self.new_front.retire_into(trash);
        self.new_front_sum.retire_into(trash);
    }
}

#[derive(Clone, Default)]
struct CellEditQueue {
    single: Option<CompactPendingEdit>,
    front: PagedStack<(CompactPendingEdit, FrontUndo)>,
    front_sum: FrontSummary,
    rebuilding: Option<Box<QueueRebuild>>,
    back: PagedStack<CompactPendingEdit>,
    back_sum: BackSummary,
    spare_front_sum: Option<Box<FrontSummary>>,
    spare_back_sum: Option<Box<BackSummary>>,
}
impl CellEditQueue {
    #[inline]
    fn is_empty(&self) -> bool {
        self.single.is_none()
            && self.front.is_empty()
            && self.rebuilding.is_none()
            && self.back.is_empty()
    }
    #[inline]
    fn eval(&self, x: Mat) -> Mat {
        if let Some(e) = self.single {
            e.apply(x)
        } else {
            let x1 = if self.front.is_empty() {
                x
            } else {
                self.front_sum.eval(x)
            };
            let x2 = if let Some(rb) = &self.rebuilding {
                rb.frozen_back_sum.eval(x1)
            } else {
                x1
            };
            if self.back.is_empty() {
                x2
            } else {
                self.back_sum.eval(x2)
            }
        }
    }
    #[inline]
    fn step_rebuild(&mut self, budget: usize, trash: &mut PageTrash) {
        let Some(rb) = self.rebuilding.as_mut() else {
            return;
        };
        for _ in 0..budget {
            if let Some(q) = rb.src_back.pop(trash) {
                let u = rb.new_front_sum.push_right(q);
                rb.new_front.push((q, u));
            } else if rb.front_cursor < self.front.len() {
                let q = self.front.get(rb.front_cursor).0;
                let u = rb.new_front_sum.push_right(q);
                rb.new_front.push((q, u));
                rb.front_cursor += 1;
            } else {
                break;
            }
        }
        if rb.src_back.is_empty() && rb.front_cursor >= self.front.len() {
            let mut done = *self.rebuilding.take().unwrap();
            if self.back.spare_leaf.is_none() {
                self.back.spare_leaf = done.src_back.spare_leaf.take();
            }
            done.src_back.retire_into(trash);
            let mut old_front = std::mem::replace(&mut self.front, done.new_front);
            if self.front.spare_leaf.is_none() {
                self.front.spare_leaf = old_front.spare_leaf.take();
            }
            old_front.retire_into(trash);
            let mut old_front_sum = std::mem::replace(&mut self.front_sum, done.new_front_sum);
            old_front_sum.clear(trash);
            if let Some(mut prev_spare) = self.spare_front_sum.replace(Box::new(old_front_sum)) {
                prev_spare.retire_into(trash);
            }
            done.frozen_back_sum.clear(trash);
            if let Some(mut prev_spare) =
                self.spare_back_sum.replace(Box::new(done.frozen_back_sum))
            {
                prev_spare.retire_into(trash);
            }
        }
    }
    #[inline]
    fn check_or_step_rebuild(&mut self, trash: &mut PageTrash) {
        if self.rebuilding.is_some() {
            self.step_rebuild(3, trash);
        }
        if self.rebuilding.is_none() && self.back.len() > self.front.len() {
            let src_back = std::mem::take(&mut self.back);
            let fresh_back_sum = self
                .spare_back_sum
                .take()
                .map_or_else(BackSummary::default, |b| *b);
            let frozen_back_sum = std::mem::replace(&mut self.back_sum, fresh_back_sum);
            let new_front_sum = self
                .spare_front_sum
                .take()
                .map_or_else(FrontSummary::default, |f| *f);
            self.rebuilding = Some(Box::new(QueueRebuild {
                src_back,
                frozen_back_sum,
                new_front: PagedStack::default(),
                new_front_sum,
                front_cursor: 0,
            }));
            self.step_rebuild(3, trash);
        }
    }
    #[inline]
    fn push_back(&mut self, e: CompactPendingEdit, trash: &mut PageTrash) {
        if self.front.is_empty() && self.rebuilding.is_none() && self.back.is_empty() {
            if let Some(first) = self.single.take() {
                let undo = self.front_sum.push_right(first);
                self.front.push((first, undo));
                self.back_sum.push_left(e, trash);
                self.back.push(e);
            } else {
                self.single = Some(e);
            }
            return;
        }
        self.back_sum.push_left(e, trash);
        self.back.push(e);
        self.check_or_step_rebuild(trash);
    }
    #[inline]
    fn pop_front(&mut self, trash: &mut PageTrash) -> Option<CompactPendingEdit> {
        if let Some(e) = self.single.take() {
            return Some(e);
        }
        let (e, undo) = self.front.pop(trash)?;
        if self.front.is_empty() {
            self.front_sum.clear(trash);
        } else {
            self.front_sum.undo(undo);
        }
        if let Some(rb) = self.rebuilding.as_mut() {
            if rb.front_cursor > self.front.len() {
                let (_, rb_undo) = rb.new_front.pop(trash).expect("copied front top");
                if rb.new_front.is_empty() {
                    rb.new_front_sum.clear(trash);
                } else {
                    rb.new_front_sum.undo(rb_undo);
                }
                rb.front_cursor = self.front.len();
            }
        }
        self.check_or_step_rebuild(trash);
        Some(e)
    }
    #[inline]
    fn retire_into(&mut self, trash: &mut PageTrash) {
        self.single = None;
        self.front.retire_into(trash);
        self.front_sum.retire_into(trash);
        if let Some(mut rb) = self.rebuilding.take() {
            rb.retire_into(trash);
        }
        self.back.retire_into(trash);
        self.back_sum.retire_into(trash);
        if let Some(mut f) = self.spare_front_sum.take() {
            f.retire_into(trash);
        }
        if let Some(mut b) = self.spare_back_sum.take() {
            b.retire_into(trash);
        }
    }
}

/// Real-time de-amortized RLE FIFO queue for `transfers` backed by [`PagedStack`]
/// (0 heap allocations for single-run cells; zero `VecDeque` ring reallocations;
/// incremental page reclamation on rebuild swap).
#[derive(Clone)]
struct RunFifoRebuild {
    src_back: PagedStack<PendingRun>,
    new_front: PagedStack<PendingRun>,
    front_cursor: usize,
}
impl RunFifoRebuild {
    #[inline]
    fn retire_into(&mut self, trash: &mut PageTrash) {
        self.src_back.retire_into(trash);
        self.new_front.retire_into(trash);
    }
}
#[derive(Clone, Default)]
struct PagedRunFifo {
    single: Option<PendingRun>,
    front: PagedStack<PendingRun>,
    rebuilding: Option<Box<RunFifoRebuild>>,
    back: PagedStack<PendingRun>,
}
impl PagedRunFifo {
    #[inline]
    fn is_empty(&self) -> bool {
        self.single.is_none()
            && self.front.is_empty()
            && self.rebuilding.is_none()
            && self.back.is_empty()
    }
    #[inline]
    fn step_rebuild(&mut self, budget: usize, trash: &mut PageTrash) {
        let Some(rb) = self.rebuilding.as_mut() else {
            return;
        };
        for _ in 0..budget {
            if let Some(r) = rb.src_back.pop(trash) {
                rb.new_front.push(r);
            } else if rb.front_cursor < self.front.len() {
                rb.new_front.push(self.front.get(rb.front_cursor));
                rb.front_cursor += 1;
            } else {
                break;
            }
        }
        if rb.src_back.is_empty() && rb.front_cursor >= self.front.len() {
            let mut done = *self.rebuilding.take().unwrap();
            if self.back.spare_leaf.is_none() {
                self.back.spare_leaf = done.src_back.spare_leaf.take();
            }
            done.src_back.retire_into(trash);
            let mut old_front = std::mem::replace(&mut self.front, done.new_front);
            if self.front.spare_leaf.is_none() {
                self.front.spare_leaf = old_front.spare_leaf.take();
            }
            old_front.retire_into(trash);
        }
    }
    #[inline]
    fn check_or_step_rebuild(&mut self, trash: &mut PageTrash) {
        if self.rebuilding.is_some() {
            self.step_rebuild(3, trash);
        }
        if self.rebuilding.is_none() && self.back.len() > self.front.len() {
            let src_back = std::mem::take(&mut self.back);
            self.rebuilding = Some(Box::new(RunFifoRebuild {
                src_back,
                new_front: PagedStack::default(),
                front_cursor: 0,
            }));
            self.step_rebuild(3, trash);
        }
    }
    #[inline]
    fn push_edit(&mut self, e: CompactPendingEdit, trash: &mut PageTrash) {
        if !self.back.is_empty() {
            let last = self.back.len() - 1;
            let tail = self.back.get_mut(last);
            if tail.edit == e && tail.count < u32::MAX {
                tail.count += 1;
                return;
            }
        } else if self.front.is_empty() && self.rebuilding.is_none() {
            if let Some(s) = self.single.as_mut() {
                if s.edit == e && s.count < u32::MAX {
                    s.count += 1;
                    return;
                }
                let first = self.single.take().unwrap();
                self.front.push(first);
                self.back.push(PendingRun { edit: e, count: 1 });
                return;
            }
            self.single = Some(PendingRun { edit: e, count: 1 });
            return;
        }
        self.back.push(PendingRun { edit: e, count: 1 });
        self.check_or_step_rebuild(trash);
    }
    #[inline]
    fn pop_edit(&mut self, trash: &mut PageTrash) -> Option<CompactPendingEdit> {
        if let Some(s) = self.single.as_mut() {
            let e = s.edit;
            if s.count > 1 {
                s.count -= 1;
            } else {
                self.single = None;
            }
            return Some(e);
        }
        if self.front.is_empty() {
            return None;
        }
        let top_idx = self.front.len() - 1;
        let top = self.front.get_mut(top_idx);
        let e = top.edit;
        if top.count > 1 {
            top.count -= 1;
            if let Some(rb) = self.rebuilding.as_mut() {
                if rb.front_cursor > top_idx {
                    let rb_top = rb.new_front.len() - 1;
                    rb.new_front.get_mut(rb_top).count -= 1;
                }
            }
            return Some(e);
        }
        let _ = self.front.pop(trash);
        if let Some(rb) = self.rebuilding.as_mut() {
            if rb.front_cursor > self.front.len() {
                let _ = rb.new_front.pop(trash).expect("copied transfer front top");
                rb.front_cursor = self.front.len();
            }
        }
        self.check_or_step_rebuild(trash);
        Some(e)
    }
    #[inline]
    fn retire_into(&mut self, trash: &mut PageTrash) {
        self.single = None;
        self.front.retire_into(trash);
        if let Some(mut rb) = self.rebuilding.take() {
            rb.retire_into(trash);
        }
        self.back.retire_into(trash);
    }
}

#[derive(Clone, Default)]
struct CellPendingEdits {
    transfers: PagedRunFifo,
    queue: CellEditQueue,
    after_transfers: Mat,
    projected: Mat,
}
impl CellPendingEdits {
    #[inline]
    fn new(base: Mat) -> Self {
        Self {
            transfers: PagedRunFifo::default(),
            queue: CellEditQueue::default(),
            after_transfers: base,
            projected: base,
        }
    }
    #[inline]
    fn push(&mut self, e: CompactPendingEdit, is_transfer: bool, trash: &mut PageTrash) {
        if is_transfer {
            self.transfers.push_edit(e, trash);
            let prev = self.after_transfers;
            self.after_transfers = e.apply(prev);
            if self.after_transfers != prev {
                self.projected = self.queue.eval(self.after_transfers);
            }
        } else {
            self.queue.push_back(e, trash);
            self.projected = e.apply(self.projected);
        }
    }
    #[inline]
    fn pop(&mut self, is_transfer: bool, trash: &mut PageTrash) -> Option<CompactPendingEdit> {
        if is_transfer {
            self.transfers.pop_edit(trash)
        } else {
            let out = self.queue.pop_front(trash)?;
            if self.transfers.is_empty() {
                self.after_transfers = out.apply(self.after_transfers);
            }
            Some(out)
        }
    }
    #[inline]
    fn is_empty(&self) -> bool {
        self.transfers.is_empty() && self.queue.is_empty()
    }
    #[inline]
    fn retire_into(&mut self, trash: &mut PageTrash) {
        self.transfers.retire_into(trash);
        self.queue.retire_into(trash);
    }
}

/// Fixed-depth 64-way radix tree (`64^7 = 4,398,046,511,104` voxel address space,
/// 0 bytes allocated when empty) mapping `(chunk_index << 15) | voxel_in_chunk`
/// to [`CellPendingEdits`] in strict worst-case O(1) without hash rehashing.
#[derive(Clone)]
struct CellRadixBranch<T> {
    used: u8,
    slots: [Option<Box<T>>; 64],
}
impl<T> CellRadixBranch<T> {
    fn new() -> Box<Self> {
        Box::new(Self {
            used: 0,
            slots: std::array::from_fn(|_| None),
        })
    }
}
type CellRadixL1 = CellRadixBranch<CellPendingEdits>;
type CellRadixL2 = CellRadixBranch<CellRadixL1>;
type CellRadixL3 = CellRadixBranch<CellRadixL2>;
type CellRadixL4 = CellRadixBranch<CellRadixL3>;
type CellRadixL5 = CellRadixBranch<CellRadixL4>;
type CellRadixL6 = CellRadixBranch<CellRadixL5>;
type CellRadixL7 = CellRadixBranch<CellRadixL6>;

#[derive(Clone, Default)]
struct PendingCellEditsMap {
    root: Option<Box<CellRadixL7>>,
    trash: PageTrash,
}
impl PendingCellEditsMap {
    /// Clears every live cell while carrying the retired-page backlog forward,
    /// so a queue reset never drops already-retired pages synchronously and
    /// idle ticks keep draining them at the bounded per-op budget.
    fn reset_keeping_retired_pages(&mut self) {
        let trash = std::mem::take(&mut self.trash);
        *self = Self::default();
        self.trash = trash;
    }
    #[inline]
    fn pack_key((chunk, voxel): (usize, usize)) -> u64 {
        let k = ((chunk as u64) << 15) | (voxel as u64);
        assert!(k < (1u64 << 42), "voxel radix key exceeds 42-bit space");
        k
    }
    #[inline]
    fn get(&self, key: (usize, usize)) -> Option<&CellPendingEdits> {
        let k = Self::pack_key(key);
        let l7 = self.root.as_ref()?;
        let l6 = l7.slots[((k >> 36) & 63) as usize].as_ref()?;
        let l5 = l6.slots[((k >> 30) & 63) as usize].as_ref()?;
        let l4 = l5.slots[((k >> 24) & 63) as usize].as_ref()?;
        let l3 = l4.slots[((k >> 18) & 63) as usize].as_ref()?;
        let l2 = l3.slots[((k >> 12) & 63) as usize].as_ref()?;
        let l1 = l2.slots[((k >> 6) & 63) as usize].as_ref()?;
        l1.slots[(k & 63) as usize].as_deref()
    }
    #[inline]
    fn get_mut_in_root(
        root: &mut Option<Box<CellRadixL7>>,
        k: u64,
    ) -> Option<&mut CellPendingEdits> {
        let l7 = root.as_mut()?;
        let l6 = l7.slots[((k >> 36) & 63) as usize].as_mut()?;
        let l5 = l6.slots[((k >> 30) & 63) as usize].as_mut()?;
        let l4 = l5.slots[((k >> 24) & 63) as usize].as_mut()?;
        let l3 = l4.slots[((k >> 18) & 63) as usize].as_mut()?;
        let l2 = l3.slots[((k >> 12) & 63) as usize].as_mut()?;
        let l1 = l2.slots[((k >> 6) & 63) as usize].as_mut()?;
        l1.slots[(k & 63) as usize].as_deref_mut()
    }
    #[inline]
    fn get_mut_and_trash(
        &mut self,
        key: (usize, usize),
    ) -> (Option<&mut CellPendingEdits>, &mut PageTrash) {
        let k = Self::pack_key(key);
        let cell = Self::get_mut_in_root(&mut self.root, k);
        (cell, &mut self.trash)
    }
    #[inline]
    fn insert_new(&mut self, key: (usize, usize), cell: CellPendingEdits) {
        let k = Self::pack_key(key);
        let [i6, i5, i4, i3, i2, i1, i0] = [
            ((k >> 36) & 63) as usize,
            ((k >> 30) & 63) as usize,
            ((k >> 24) & 63) as usize,
            ((k >> 18) & 63) as usize,
            ((k >> 12) & 63) as usize,
            ((k >> 6) & 63) as usize,
            (k & 63) as usize,
        ];
        let l7 = self.root.get_or_insert_with(CellRadixL7::new);
        if l7.slots[i6].is_none() {
            l7.used += 1;
            l7.slots[i6] = Some(CellRadixL6::new());
        }
        let l6 = l7.slots[i6].as_mut().unwrap();
        if l6.slots[i5].is_none() {
            l6.used += 1;
            l6.slots[i5] = Some(CellRadixL5::new());
        }
        let l5 = l6.slots[i5].as_mut().unwrap();
        if l5.slots[i4].is_none() {
            l5.used += 1;
            l5.slots[i4] = Some(CellRadixL4::new());
        }
        let l4 = l5.slots[i4].as_mut().unwrap();
        if l4.slots[i3].is_none() {
            l4.used += 1;
            l4.slots[i3] = Some(CellRadixL3::new());
        }
        let l3 = l4.slots[i3].as_mut().unwrap();
        if l3.slots[i2].is_none() {
            l3.used += 1;
            l3.slots[i2] = Some(CellRadixL2::new());
        }
        let l2 = l3.slots[i2].as_mut().unwrap();
        if l2.slots[i1].is_none() {
            l2.used += 1;
            l2.slots[i1] = Some(CellRadixL1::new());
        }
        let l1 = l2.slots[i1].as_mut().unwrap();
        debug_assert!(l1.slots[i0].is_none());
        l1.used += 1;
        l1.slots[i0] = Some(Box::new(cell));
    }
    #[inline]
    fn pop_and_prune(&mut self, key: (usize, usize), is_transfer: bool) -> Option<CompactPendingEdit> {
        let k = Self::pack_key(key);
        let [i6, i5, i4, i3, i2, i1, i0] = [
            ((k >> 36) & 63) as usize,
            ((k >> 30) & 63) as usize,
            ((k >> 24) & 63) as usize,
            ((k >> 18) & 63) as usize,
            ((k >> 12) & 63) as usize,
            ((k >> 6) & 63) as usize,
            (k & 63) as usize,
        ];
        let root = &mut self.root;
        let trash = &mut self.trash;
        let l7 = root.as_mut()?;
        let l6 = l7.slots[i6].as_mut()?;
        let l5 = l6.slots[i5].as_mut()?;
        let l4 = l5.slots[i4].as_mut()?;
        let l3 = l4.slots[i3].as_mut()?;
        let l2 = l3.slots[i2].as_mut()?;
        let l1 = l2.slots[i1].as_mut()?;
        let cell = l1.slots[i0].as_mut()?;
        let popped = cell.pop(is_transfer, trash);
        if cell.is_empty() {
            cell.retire_into(trash);
            l1.slots[i0] = None;
            l1.used -= 1;
            if l1.used == 0 {
                l2.slots[i1] = None;
                l2.used -= 1;
                if l2.used == 0 {
                    l3.slots[i2] = None;
                    l3.used -= 1;
                    if l3.used == 0 {
                        l4.slots[i3] = None;
                        l4.used -= 1;
                        if l4.used == 0 {
                            l5.slots[i4] = None;
                            l5.used -= 1;
                            if l5.used == 0 {
                                l6.slots[i5] = None;
                                l6.used -= 1;
                                if l6.used == 0 {
                                    l7.slots[i6] = None;
                                    l7.used -= 1;
                                    if l7.used == 0 {
                                        *root = None;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        popped
    }
}

#[cfg(test)]
#[path = "world_pending_dig_tests.rs"]
mod pending_dig_tests;
impl PendingDigs {
    fn new(chunks: usize) -> Self {
        Self {
            chunks: vec![None; chunks],
            totals: vec![0; chunks],
            epochs: vec![1; chunks],
        }
    }
    fn add(&mut self, (chunk, voxel): (usize, usize)) {
        let table =
            self.chunks[chunk].get_or_insert_with(|| vec![0; CS * CS * CS].into_boxed_slice());
        table[voxel] += 1;
        self.totals[chunk] += 1;
        self.epochs[chunk] = self.epochs[chunk].wrapping_add(1);
    }
    fn remove(&mut self, (chunk, voxel): (usize, usize)) {
        let table = self.chunks[chunk].as_mut().expect("queued dig indexed");
        assert!(table[voxel] > 0, "queued dig indexed");
        table[voxel] -= 1;
        self.totals[chunk] -= 1;
        if self.totals[chunk] == 0 {
            self.chunks[chunk] = None;
        }
        self.epochs[chunk] = self.epochs[chunk].wrapping_add(1);
    }
    fn contains(&self, (chunk, voxel): (usize, usize)) -> bool {
        self.chunks[chunk].as_ref().is_some_and(|t| t[voxel] > 0)
    }
    fn clear(&mut self) {
        for ((table, total), epoch) in self
            .chunks
            .iter_mut()
            .zip(&mut self.totals)
            .zip(&mut self.epochs)
        {
            if *total > 0 {
                *table = None;
                *total = 0;
                *epoch = epoch.wrapping_add(1);
            }
        }
    }
}

/// Что вернул дренаж очереди.
#[derive(Clone, Copy, Default, Debug)]
pub struct FlushStats {
    /// Сколько правок применено в этот тик.
    pub applied: usize,
    /// Сколько осталось в очереди — это отставание, и оно видно игроку.
    pub queued: usize,
    /// Сколько правок ничего не изменили: воксель уже был таким.
    pub noop: usize,
    /// Сколько чанков пришлось построить из генератора. Самая дорогая
    /// часть дренажа, и она ограничена своим потолком (ADR-114).
    pub materialized: usize,
    /// Дренаж остановлен потолком материализаций, а не потолком правок.
    pub materialize_capped: bool,
    /// Сколько правок отложено потолком материализаций на следующий тик.
    pub deferred: usize,
    /// Сколько записей очереди просмотрено — вместе с пустыми.
    ///
    /// Это число, а не `applied`, ограничено потолком просмотра.
    /// Применённые правки считают **затронутые воксели** (ADR-045),
    /// а пустая правка не трогает ни одного — но найти это всё равно
    /// надо, и стоит это столько же (ADR-182).
    pub examined: usize,
}

/// Lazily computed summary of one navigation floor tile.
type FloorTile = ([Mat; 2], [u16; 2], Option<u16>, bool);

/// Isolated 8x8 per-column floor and yielding-span summary for fine `Probe`
/// queries. Stored separately from `World::floor_tiles` so on-demand warming
/// never alters cold vs warm `prepared_floor_tile*` / `prepared_level_area`
/// paths across worker counts or `save/load`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeFloorTile {
    pub key: [Mat; 2],
    pub bounds: [u16; 2],
    pub yielding_mask: u64,
    pub heights: [u16; 64],
    pub spans: [[u16; 2]; 64],
}

#[derive(Clone)]
pub struct World {
    pub nx: u32,
    pub ny: u32,
    pub nz: u32,
    /// Потолок затронутых вокселей за тик.
    pub max_edits_per_tick: usize,
    /// Сколько чанков разрешено построить из генератора за тик.
    /// Второй потолок дренажа — см. ADR-114.
    pub max_materialize_per_tick: usize,
    /// Сколько уже построено в текущем тике.
    ///
    /// Считается **за тик, а не за дренаж**: дренажей в тике три —
    /// копка, отрывы каскада, запекание тел (ADR-125), — и потолок,
    /// живущий внутри одного `flush`, втрое больше объявленного.
    /// Именно так и было, пока D-7 не переехала на движок (ADR-132).
    materialized_in_tick: usize,
    /// Идёт ли тик. Тот, кто зовёт `flush` напрямую, тика не
    /// объявляет, и для него потолок остаётся на дренаж.
    in_tick: bool,
    /// Сколько правок применено и просмотрено в текущем тике — по той
    /// же причине, что материализации: потолок правок и потолок
    /// просмотра считаются за тик, а не за дренаж (ADR-132, ADR-431).
    /// В снимок не входят: тик начинается с `begin_tick`, дренаж вне
    /// тика — с нуля.
    applied_in_tick: usize,
    examined_in_tick: usize,
    gen: Arc<dyn Generator + Send + Sync>,
    /// Слой изменений: `None` — чанк нетронут, материал у генератора.
    chunks: Vec<Option<Arc<Paletted>>>,
    /// Ordered indices of materialized chunks; avoids scanning hundreds of thousands of empty slots.
    touched_indices: std::collections::BTreeSet<u32>,
    /// Exact applied positions since the last reset. Purely a reset
    /// acceleration hint: loaded worlds and overflowing logs use the full
    /// chunk-column rebuild. It is deliberately absent from snapshots.
    reset_dirty: Option<Vec<[u32; 3]>>,
    cx: u32,
    cy: u32,
    /// Logical occupancy word covers 64 voxels on X. Only large readers
    /// opt in to a page directory. Simulation keeps its dense hot path.
    bits: Occupancy,
    /// Потолок колонки: на единицу выше самого высокого занятого
    /// воксела, ноль у пустой (ADR-313). Считается из битового объёма
    /// при сборке мира и правится вместе с ним. Это **сводка**, а не
    /// состояние: в снимок и хеш не входит и восстанавливается из тех же
    /// бит. Навигация искала пол колонки обходом от неба — сто семьдесят
    /// четыре пустые ячейки на колонку полигона.
    ceiling: Vec<u16>,
    /// Derived 8x8-column terrain tiles; a write invalidates its tile immediately.
    floor_tiles: Vec<std::sync::OnceLock<FloorTile>>,
    /// Isolated on-demand 8x8 per-column floor/yielding cache for `Probe`.
    /// Never writes to `floor_tiles` or `floor_prepared`.
    probe_floor_tiles: Vec<std::sync::OnceLock<Box<ProbeFloorTile>>>,
    /// Shared capability requirements, derived from 4x4 floor tiles.
    floor_blocks: Vec<std::sync::OnceLock<navigation_floor::Block>>,
    /// Set once `prepare_navigation` populated `floor_tiles` for the scene.
    floor_prepared: std::sync::OnceLock<()>,
    /// Tile indices invalidated since `prepare_navigation` / `refresh_dirty_floor_tiles`.
    dirty_floor_tiles: Vec<u32>,
    wx: u32,
    /// Очередь отложенных правок. FIFO — порядок дренажа детерминирован.
    queue: std::collections::VecDeque<Edit>,
    /// Derived counts of queued removals, including transfers. A cell
    /// already paid for must not be claimed again before its edit drains.
    /// Counts retain duplicates from legacy queues; never saved or hashed.
    pending_digs: PendingDigs,
    /// Derived counts of transfer removals (`self.transfers`, ADR-431, plus any
    /// in-place `LEGACY_BODY_SOURCE_BY` removals in `queue` from pre-v41 saves).
    /// Identifies un-drained detached body source cells without stalling
    /// collapse on unrelated ordinary queued digs; never saved or hashed.
    pending_transfer_digs: PendingDigs,
    pending_transfer_digs_count: usize,
    /// Per-voxel FIFO index of queued `transfers` and `queue` edits for O(1)
    /// post-drain occupancy/material projection; empty on construction (`0`
    /// base bytes), derived from the queues, never saved or hashed.
    pending_cell_edits: PendingCellEditsMap,
    /// Передачи материи между миром и телом (ADR-431): исходные ячейки
    /// оторванного тела и запекание приземлившегося. Дренаж берёт их
    /// первыми и целиком — их число ограничено тем, кто их ставит, —
    /// чтобы клетки тела не стояли в мире за хвостом копки, где их
    /// снимет копатель, а тело потом запечёт обратно. Своя очередь
    /// FIFO: в голове общей поздний отрыв обгонял бы ранний.
    transfers: std::collections::VecDeque<Edit>,
    /// Правки, применённые в текущем тике. Это и есть поток для рендера
    /// (ADR-103) и вход связности с навигацией.
    applied: Vec<Edit>,
    /// Что **снято** последним дренажем: заказчик и материал, который
    /// в вокселе был. Только настоящие снятия — укладка и пустая правка
    /// сюда не попадают.
    ///
    /// Отдельным списком, а не полем правки: материал «до» известен
    /// только в момент применения, и класть его в очередь значило бы
    /// хранить в ней поле, которое до дренажа не значит ничего.
    taken: Vec<(u32, Mat)>,
    /// Completed requests, including no-ops, with the material before the edit.
    completed: Vec<(Edit, Mat)>,
    /// Переиспользуемый буфер отложенного: дренаж идёт каждый тик,
    /// и выделять его заново незачем.
    defer_buf: Vec<Edit>,
    /// Сколько чанков материализовано из генератора. Каждый стоит
    /// полного обхода чанка, и на первом касании это пик — см. D-7.
    pub materialized: u64,
    /// Derived monotonic counter incremented whenever committed voxel occupancy/materials
    /// change (`flush`/`flush_transfers` with `applied > 0`, `restore_pristine`,
    /// `reset_generator_regions`, `load`). Never saved or hashed.
    mutation_epoch: u64,
    /// Derived monotonic counter incremented on every `flush`, `flush_transfers`, reset, or `load`
    /// (tracks whether `edits()` was overwritten/appended across multiple calls). Never saved or hashed.
    flush_epoch: u64,
    /// Derived per-chunk monotonic counter incremented whenever committed voxel contents
    /// in that chunk change (`apply`, reset, `load`). Never saved or hashed.
    chunk_epoch: Vec<u64>,
    /// Optional published queue length on a client read-replica; never saved or hashed.
    published_queued: Option<usize>,
}

/// Запомненный чанк для [`World::material_cached`].
#[derive(Clone, Copy, Debug)]
pub struct MatCursor {
    ci: usize,
    ox: u32,
    oy: u32,
    oz: u32,
    valid: bool,
}

/// Сколько потоков строят битовый объём на старте.
///
/// Число зафиксировано, а не взято у ОС (`CLAUDE.md`): от него зависит
/// только время, но не результат — каждый поток пишет свои слова,
/// а слово это чистая функция генератора, и это проверяется тестом.
/// Восемь — по числу ядер машины замеров (ADR-228).
const FILL_THREADS: usize = 8;

/// Меньше этого колонок объём строится в один поток: запуск потоков
/// стоит дороже самой работы (ADR-080).
const FILL_PARALLEL_FROM: u64 = 1 << 14;

/// Построить битовый объём занятости из генератора.
///
/// **Колонками, а не по вокселю.** Генератор считает высоту поверхности,
/// толщину почвы и узлы трёхмерного шума один раз на колонку (ADR-114);
/// повоксельный обход пересчитывал их на каждый воксел и стоил
/// 213 нс за воксел — на километре это тридцать часов (ADR-228).
///
/// **Параллельно по полосам `z`.** Слова полосы `[z0, z1)` при одном `y`
/// лежат подряд, поэтому объём режется на такие отрезки и каждый поток
/// получает свои. Слово — чистая функция генератора, и число потоков
/// на результат не влияет: это проверяется тестом, а не подразумевается.
///
/// Слово собирается целиком в местном буфере и пишется в объём один
/// раз, а не по биту: ряды разных `y` лежат далеко друг от друга,
/// и запись по биту била бы в новую строку кэша на каждый воксел.
fn fill_bits(
    nx: u32,
    ny: u32,
    nz: u32,
    wx: u32,
    g: &(dyn Generator + Send + Sync),
    threads: usize,
) -> Vec<u64> {
    let (wxu, nyu, nzu) = (wx as usize, ny as usize, nz as usize);
    let mut bits = vec![0u64; wxu * nyu * nzu];
    if nx == 0 || ny == 0 || nz == 0 {
        return bits;
    }
    let threads = threads.clamp(1, nzu);
    // Ширина полосы по `z`; последняя короче.
    let zw = nzu.div_ceil(threads);
    let bands = nzu.div_ceil(zw);
    // Каждый ряд `y` режется на полосы отдельно: последняя полоса ряда
    // короче, и сплошной `chunks_mut` по объёму съехал бы с раскладки.
    let mut per: Vec<Vec<&mut [u64]>> = (0..bands).map(|_| Vec::with_capacity(nyu)).collect();
    for row in bits.chunks_mut(nzu * wxu) {
        for (b, piece) in row.chunks_mut(zw * wxu).enumerate() {
            per[b].push(piece);
        }
    }
    let fill = |b: usize, mut rows: Vec<&mut [u64]>| {
        let z0 = (b * zw) as u32;
        let z1 = ((b + 1) * zw).min(nzu) as u32;
        let mut col = vec![AIR; nyu];
        let mut word = vec![0u64; nyu];
        for z in z0..z1 {
            let zo = (z - z0) as usize * wxu;
            for x0 in (0..nx).step_by(64) {
                word.iter_mut().for_each(|v| *v = 0);
                for x in x0..(x0 + 64).min(nx) {
                    g.column(x, z, 0, &mut col);
                    let sh = x & 63;
                    for (v, &m) in word.iter_mut().zip(col.iter()) {
                        *v |= u64::from(m != AIR) << sh;
                    }
                }
                let w = zo + (x0 >> 6) as usize;
                for (row, &v) in rows.iter_mut().zip(word.iter()) {
                    row[w] = v;
                }
            }
        }
    };
    if bands == 1 {
        fill(0, per.pop().unwrap_or_default());
    } else {
        std::thread::scope(|sc| {
            for (b, rows) in per.into_iter().enumerate() {
                let fill = &fill;
                sc.spawn(move || fill(b, rows));
            }
        });
    }
    bits
}

/// Потолок каждой колонки из готового битового объёма (ADR-313).
///
/// Обход идёт сверху вниз по рядам `y` и помнит, какие колонки уже
/// ответили: пустое небо — это нулевые слова, они пропускаются целиком,
/// а ниже поверхности почти каждая колонка отвечает за первые же ряды.
/// У мира есть дно-рамка (ADR-034), поэтому к `y = 0` отвечают все.
fn fill_ceiling(nx: u32, ny: u32, nz: u32, wx: u32, bits: &[u64]) -> Vec<u16> {
    let (wxu, nzu) = (wx as usize, nz as usize);
    let mut ceiling = vec![0u16; nx as usize * nzu];
    if nx == 0 || ny == 0 || nz == 0 {
        return ceiling;
    }
    let mut done = vec![0u64; wxu * nzu];
    let mut left = nx as usize * nzu;
    for y in (0..ny).rev() {
        if left == 0 {
            break;
        }
        let row = y as usize * nzu * wxu;
        for z in 0..nzu {
            for w in 0..wxu {
                let i = z * wxu + w;
                let fresh = bits[row + i] & !done[i];
                if fresh == 0 {
                    continue;
                }
                done[i] |= fresh;
                let mut rest = fresh;
                while rest != 0 {
                    let b = rest.trailing_zeros();
                    rest &= rest - 1;
                    let x = w as u32 * 64 + b;
                    if x < nx {
                        ceiling[x as usize + nx as usize * z] = (y + 1) as u16;
                        left -= 1;
                    }
                }
            }
        }
    }
    ceiling
}

impl World {
    /// Size of the base buffers allocated by world construction.
    pub fn base_allocation_bytes([nx, ny, nz]: [u32; 3]) -> Option<u64> {
        use std::{mem::size_of, sync::OnceLock};
        let [nx, ny, nz] = [nx, ny, nz].map(u64::from);
        let occupancy_bytes = Occupancy::base_allocation_bytes([nx, ny, nz])?;
        let columns = nx.checked_mul(nz)?;
        let [cx, cy, cz] = [nx, ny, nz].map(|n| n.div_ceil(CS as u64));
        let chunks = cx.checked_mul(cy)?.checked_mul(cz)?;
        let chunk_bytes = size_of::<Option<Arc<Paletted>>>()
            + size_of::<u64>()
            + 2 * (size_of::<Option<Box<[u32]>>>() + size_of::<u32>() + size_of::<u64>());
        let floor_tiles = nx.div_ceil(8).checked_mul(nz.div_ceil(8))?;
        let floor_blocks = nx.div_ceil(32).checked_mul(nz.div_ceil(32))?;
        occupancy_bytes
            .checked_add(columns.checked_mul(size_of::<u16>() as u64)?)?
            .checked_add(chunks.checked_mul(chunk_bytes as u64)?)?
            .checked_add(floor_tiles.checked_mul(size_of::<OnceLock<FloorTile>>() as u64)?)?
            .checked_add(
                floor_tiles.checked_mul(size_of::<OnceLock<Box<ProbeFloorTile>>>() as u64)?,
            )?
            .checked_add(
                floor_blocks.checked_mul(size_of::<OnceLock<navigation_floor::Block>>() as u64)?,
            )
    }

    /// Создать мир и построить битовый объём из генератора.
    ///
    /// Построение — единственное место, где генератор обходится целиком;
    /// дальше мир живёт правками.
    ///
    /// **Колонкой, а не вокселем** (ADR-114, ADR-227). Повоксельный
    /// обход спрашивал у генератора высоту поверхности и четыре узла
    /// решётки шума заново на каждый воксель; колонка считает их раз
    /// на столб. Замерено на 512×256×512: 14.3 с против 2.5 с.
    /// Значение бит в бит то же — на этом стоит
    /// `column_matches_per_voxel_material` в `worldgen`.
    ///
    /// Срез `z` собирается в отдельном буфере и переливается в объём
    /// целыми строками. Писать прямо в `bits` нельзя по цене: у строк
    /// одного столба шаг `nz * wx` слов, то есть промах кэша на каждый
    /// воксель высоты.
    pub fn new(
        nx: u32,
        ny: u32,
        nz: u32,
        max_edits_per_tick: usize,
        g: Box<dyn Generator + Send + Sync>,
    ) -> World {
        Self::generate([nx, ny, nz], max_edits_per_tick, g, None)
    }

    /// Same physical world as new(). Capture any exact 8x8 floor proofs
    /// available during paged construction. prepare_navigation completes
    /// the unknown tiles, neighbouring joins and capability blocks.
    pub fn new_for_navigation(
        size: [u32; 3],
        max_edits_per_tick: usize,
        g: Box<dyn Generator + Send + Sync>,
        yielding: [Mat; 2],
    ) -> World {
        Self::generate(size, max_edits_per_tick, g, Some(yielding))
    }

    fn generate(
        [nx, ny, nz]: [u32; 3],
        max_edits_per_tick: usize,
        g: Box<dyn Generator + Send + Sync>,
        yielding: Option<[Mat; 2]>,
    ) -> World {
        let threads = if u64::from(nx) * u64::from(nz) < FILL_PARALLEL_FROM {
            1
        } else {
            FILL_THREADS
        };
        if Occupancy::should_page([nx, ny, nz]) {
            let gen: Arc<dyn Generator + Send + Sync> = Arc::from(g);
            let slots = yielding.filter(|_| u16::try_from(ny).is_ok())
                .map(|_| Self::empty_floor_tiles(nx, nz));
            let floors = yielding.zip(slots.as_deref());
            let (bits, ceiling) =
                Occupancy::build_paged([nx, ny, nz], gen.as_ref(), threads, floors);
            return Self::with_occupancy([nx, ny, nz], max_edits_per_tick, gen, bits, ceiling, slots);
        }
        let wx = nx.div_ceil(64);
        let bits = fill_bits(nx, ny, nz, wx, g.as_ref(), threads);
        World::assemble(nx, ny, nz, max_edits_per_tick, g, bits)
    }

    /// Мир поверх **готового** битового объёма — из кэша карты (ADR-228).
    ///
    /// Объём обязан быть тем самым, что построил бы [`World::new`] от
    /// этого же генератора: мир этого не проверяет, за ключ кэша
    /// и выборочную сверку отвечает тот, кто объём прочитал.
    /// Неверная длина — `None`.
    pub fn from_bits(
        nx: u32,
        ny: u32,
        nz: u32,
        max_edits_per_tick: usize,
        g: Box<dyn Generator + Send + Sync>,
        bits: Vec<u64>,
    ) -> Option<World> {
        let wx = nx.div_ceil(64);
        if bits.len() != wx as usize * ny as usize * nz as usize {
            return None;
        }
        Some(World::assemble(nx, ny, nz, max_edits_per_tick, g, bits))
    }

    fn assemble(
        nx: u32,
        ny: u32,
        nz: u32,
        max_edits_per_tick: usize,
        g: Box<dyn Generator + Send + Sync>,
        mut bits: Vec<u64>,
    ) -> World {
        let wx = nx.div_ceil(64);
        if nx % 64 != 0 {
            let tail = u64::MAX >> (64 - (nx % 64));
            let wxu = wx as usize;
            for row in bits.chunks_exact_mut(wxu) {
                row[wxu - 1] &= tail;
            }
        }
        let ceiling = fill_ceiling(nx, ny, nz, wx, &bits);
        let occ = Occupancy::from_dense_or_paged([nx, ny, nz], bits);
        Self::with_occupancy([nx, ny, nz], max_edits_per_tick, Arc::from(g), occ, ceiling, None)
    }

    /// Build just the unchanged procedural base of a second reader, with
    /// independent edits and queues. The immutable generator is shared.
    /// A touched world needs the normal snapshot/restore path instead.
    pub fn pristine_reader(&self, max_edits_per_tick: usize) -> Option<World> {
        if self.touched_chunks() != 0 {
            return None;
        }
        let size = [self.nx, self.ny, self.nz];
        Some(Self::with_occupancy(
            size,
            max_edits_per_tick,
            self.gen.clone(),
            self.bits.copy_for_reader(size),
            self.ceiling.clone(),
            None,
        ))
    }

    /// A pristine replica may reuse exact bounds for the requested
    /// yielding materials. Each OnceLock belongs to just one world so
    /// later edits invalidate its own tiles only. Leave probe state,
    /// joins, dirty queues and the completion flag to the new reader.
    pub fn pristine_reader_for_navigation(
        &self,
        max_edits_per_tick: usize,
        yielding: [Mat; 2],
    ) -> Option<World> {
        let reader = self.pristine_reader(max_edits_per_tick)?;
        if self.floor_prepared.get().is_some() && self.dirty_floor_tiles.is_empty() {
            for (slot, old) in reader.floor_tiles.iter().zip(&self.floor_tiles) {
                if let Some(tile) = old.get().filter(|tile| tile.0 == yielding) {
                    let installed = slot.set(*tile);
                    debug_assert!(installed.is_ok());
                }
            }
        }
        Some(reader)
    }

    /// Optional, one-time conversion after loading a reader from a snapshot.
    /// Layout is a local choice and never enters a save or a state hash.
    pub fn compact_reader(&mut self) {
        self.bits.compact([self.nx, self.ny, self.nz]);
    }

    fn empty_floor_tiles(nx: u32, nz: u32) -> Vec<std::sync::OnceLock<FloorTile>> {
        (0..nx.div_ceil(8) as usize * nz.div_ceil(8) as usize)
            .map(|_| std::sync::OnceLock::new())
            .collect()
    }

    fn with_occupancy(
        [nx, ny, nz]: [u32; 3],
        max_edits_per_tick: usize,
        gen: Arc<dyn Generator + Send + Sync>,
        bits: Occupancy,
        ceiling: Vec<u16>,
        floors: Option<Vec<std::sync::OnceLock<FloorTile>>>,
    ) -> World {
        let (cx, cy, cz) = (
            nx.div_ceil(CS as u32),
            ny.div_ceil(CS as u32),
            nz.div_ceil(CS as u32),
        );
        World {
            nx,
            ny,
            nz,
            max_edits_per_tick,
            // Четыре чанка — 2.9 мс на первом касании после колоночного
            // генератора, то есть меньше трети тика. Значение подобрано
            // разгонкой в D-7 (ADR-114) и живёт здесь до тех пор, пока
            // мир не читает данные.
            max_materialize_per_tick: 4,
            materialized_in_tick: 0,
            in_tick: false,
            applied_in_tick: 0,
            examined_in_tick: 0,
            gen,
            chunks: (0..(cx * cy * cz) as usize).map(|_| None).collect(),
            touched_indices: std::collections::BTreeSet::new(),
            reset_dirty: Some(Vec::new()),
            cx,
            cy,
            bits,
            ceiling,
            floor_tiles: floors.unwrap_or_else(|| Self::empty_floor_tiles(nx, nz)),
            probe_floor_tiles: (0..nx.div_ceil(8) as usize * nz.div_ceil(8) as usize)
                .map(|_| std::sync::OnceLock::new())
                .collect(),
            floor_blocks: (0..nx.div_ceil(32) as usize * nz.div_ceil(32) as usize)
                .map(|_| std::sync::OnceLock::new())
                .collect(),
            floor_prepared: std::sync::OnceLock::new(),
            dirty_floor_tiles: Vec::new(),
            wx: nx.div_ceil(64),
            queue: std::collections::VecDeque::new(),
            pending_digs: PendingDigs::new((cx * cy * cz) as usize),
            pending_transfer_digs: PendingDigs::new((cx * cy * cz) as usize),
            pending_transfer_digs_count: 0,
            pending_cell_edits: PendingCellEditsMap::default(),
            transfers: std::collections::VecDeque::new(),
            applied: Vec::new(),
            taken: Vec::new(),
            completed: Vec::new(),
            defer_buf: Vec::new(),
            materialized: 0,
            mutation_epoch: 1,
            flush_epoch: 1,
            chunk_epoch: vec![1; (cx * cy * cz) as usize],
            published_queued: None,
        }
    }

    /// На единицу выше самого высокого занятого воксела колонки; ноль,
    /// если колонка пуста или лежит за миром (ADR-313). Тот же ответ,
    /// что у обхода колонки сверху вниз, только без обхода.
    #[inline]
    pub fn column_ceiling(&self, x: u32, z: u32) -> u32 {
        if x >= self.nx || z >= self.nz {
            return 0;
        }
        u32::from(self.ceiling[x as usize + self.nx as usize * z as usize])
    }

    /// Maximum live ceiling in a half-open X/Z rectangle. Contiguous rows
    /// avoid a bounds check per column and permit packed integer reduction.
    pub fn column_box_ceiling(&self, min: [u32; 2], max: [u32; 2]) -> u32 {
        let end = [max[0].min(self.nx), max[1].min(self.nz)];
        if min[0] >= end[0] || min[1] >= end[1] {
            return 0;
        }
        let mut top = 0;
        for z in min[1]..end[1] {
            let row = z as usize * self.nx as usize;
            top = top.max(
                self.ceiling[row + min[0] as usize..row + end[0] as usize]
                    .iter()
                    .copied()
                    .max()
                    .unwrap_or(0),
            );
        }
        u32::from(top)
    }

    /// Sparse 2-layer underpass / tunnel floor query (`Phase 2.3`).
    ///
    /// When a column has an overhead structure (bridge deck, viaduct, or rock
    /// tunnel roof) above `ref_y + min_headroom`, searches below the overhead
    /// slab for a lower solid floor within `ref_y + max_step_up` that has at
    /// least `min_headroom` contiguous air cells above it.
    ///
    /// Returns `Some((floor_y, ceiling_y, yielding_span))` where `floor_y` is the first
    /// open/yielding cell above the lower solid floor (`y + 1`), `ceiling_y` is the first
    /// non-yielding solid cell of the overhead roof above that cavity, and `yielding_span`
    /// captures any crushable foliage inside the cavity. Scanning stops at
    /// `ref_y.saturating_sub(max_drop)` so vehicles high above a tunnel never snap down.
    #[allow(clippy::too_many_arguments)]
    pub fn lower_floor_clearance(
        &self,
        x: u32,
        z: u32,
        min_headroom: u32,
        ref_y: u32,
        max_step_up: u32,
        max_drop: u32,
        yielding: &[Mat],
    ) -> Option<(u32, u32, [u16; 2])> {
        if x >= self.nx || z >= self.nz || min_headroom == 0 {
            return None;
        }
        let top = self.column_ceiling(x, z);
        if top <= ref_y.saturating_add(min_headroom) {
            return None;
        }
        let is_rigid = |y: u32| -> bool {
            self.solid(x, y, z)
                && (yielding.is_empty() || !yielding.contains(&self.material(x, y, z)))
        };
        let search_hi = ref_y.saturating_add(max_step_up).min(self.ny.saturating_sub(1));
        let search_lo = ref_y.saturating_sub(max_drop);
        let mut y = search_hi;
        // Find the first rigid solid floor cell in `[search_lo, search_hi]` with a non-rigid
        // cell directly above it, then verify `>= min_headroom` open/yielding cells capped by
        // an overhead rigid roof (`ceiling_y < top`).
        loop {
            if is_rigid(y) {
                let floor_y = y + 1;
                if floor_y + min_headroom <= self.ny && !is_rigid(floor_y) {
                    let mut air = 0u32;
                    let mut cy = floor_y;
                    let mut span = [u16::MAX, 0u16];
                    while cy < top && !is_rigid(cy) {
                        if self.solid(x, cy, z) {
                            span = [span[0].min(cy as u16), span[1].max(cy as u16)];
                        }
                        air += 1;
                        cy += 1;
                    }
                    if air >= min_headroom && cy < top {
                        return Some((floor_y, cy, span));
                    }
                }
            }
            if y <= search_lo {
                break;
            }
            y -= 1;
        }
        None
    }

    /// Prepare the shared traversal surface during map loading, before orders.
    /// Fixed workers fill disjoint tiles; values are independent of scheduling.
    pub fn prepare_navigation(&self, yielding: [Mat; 2]) {
        let columns = self.nx.div_ceil(8);
        let rows = self.nz.div_ceil(8);
        let band = rows.div_ceil(FILL_THREADS as u32).max(1);
        std::thread::scope(|scope| {
            for first in (0..rows).step_by(band as usize) {
                scope.spawn(move || {
                    for z in first..(first + band).min(rows) {
                        for x in 0..columns {
                            self.floor_tile(x, z, yielding);
                        }
                    }
                });
            }
        });
        self.prepare_floor_requirements(yielding);
        let _ = self.floor_prepared.set(());
    }

    /// Re-populate only the `8x8` floor tiles and `32x32` capability blocks
    /// invalidated since `prepare_navigation`, keeping prepared terrain queries
    /// bit-identical across continuing ticks, worker counts, and `save/load`.
    pub fn refresh_dirty_floor_tiles(&mut self, yielding: [Mat; 2]) {
        if self.floor_prepared.get().is_none() {
            self.dirty_floor_tiles.clear();
            return;
        }
        let mut tiles = std::mem::take(&mut self.dirty_floor_tiles);
        if tiles.is_empty() {
            return;
        }
        tiles.sort_unstable();
        tiles.dedup();
        let stride = self.nx.div_ceil(8);
        let block_w = self.nx.div_ceil(32);
        let block_h = self.nz.div_ceil(32);
        let mut blocks = Vec::with_capacity(tiles.len() * 2);
        for idx in tiles {
            let i = idx as usize;
            if self.floor_tiles[i]
                .get()
                .is_some_and(|(k, _, _, _)| *k != yielding)
            {
                self.floor_tiles[i].take();
            }
            let tx = idx % stride;
            let tz = idx / stride;
            let _ = self.floor_tile(tx, tz, yielding);
            let bx = tx / 4;
            let bz = tz / 4;
            blocks.push((bx, bz));
            if tx % 4 == 3 && bx + 1 < block_w {
                blocks.push((bx + 1, bz));
            }
            if tz % 4 == 3 && bz + 1 < block_h {
                blocks.push((bx, bz + 1));
            }
        }
        blocks.sort_unstable();
        blocks.dedup();
        for (bx, bz) in blocks {
            self.refresh_requirements_block(bx, bz, yielding);
        }
    }
    /// Terrain heights excluding the two crushable materials. An alternate
    /// material profile remains correct without replacing the resident cache.
    pub fn floor_tile(&self, x: u32, z: u32, yielding: [Mat; 2]) -> Option<[u16; 2]> {
        if x >= self.nx.div_ceil(8) || z >= self.nz.div_ceil(8) {
            return None;
        }
        let i = x as usize + self.nx.div_ceil(8) as usize * z as usize;
        let scan = || {
            let mut bounds = [u16::MAX, 0];
            let mut bare = true;
            let mut cursor = Self::mat_cursor();
            for z in z * 8..((z + 1) * 8).min(self.nz) {
                for x in x * 8..((x + 1) * 8).min(self.nx) {
                    let mut top = 0;
                    let ceiling = self.column_ceiling(x, z);
                    for y in (0..ceiling).rev() {
                        if !self.solid(x, y, z) {
                            continue;
                        }
                        let material = self.material_cached(&mut cursor, x, y, z);
                        if material != AIR && !yielding.contains(&material) {
                            top = (y + 1) as u16;
                            break;
                        }
                    }
                    bounds[0] = bounds[0].min(top);
                    bounds[1] = bounds[1].max(top);
                    bare &= u32::from(top) == ceiling;
                }
            }
            let clear = (bare && bounds[0] == bounds[1]).then_some(bounds[0]);
            (bounds, clear, bare)
        };
        let &(key, bounds, _, _) = self.floor_tiles[i].get_or_init(|| {
            let (bounds, clear, bare) = scan();
            (yielding, bounds, clear, bare)
        });
        Some(if key == yielding { bounds } else { scan().0 })
    }
    /// Use only an already prepared tile with the requested material profile.
    /// A fine terrain probe must not pay for a fresh 8x8 scan on a live tick.
    pub fn prepared_floor_tile(&self, x: u32, z: u32, yielding: [Mat; 2]) -> Option<[u16; 2]> {
        self.prepared_floor_tile_detail(x, z, yielding)
            .map(|(bounds, _)| bounds)
    }
    /// Prepared `[min_floor, max_floor]` together with whether every column in
    /// the 8x8 tile has zero yielding voxels above its non-yielding floor.
    pub fn prepared_floor_tile_detail(
        &self,
        x: u32,
        z: u32,
        yielding: [Mat; 2],
    ) -> Option<([u16; 2], bool)> {
        if x >= self.nx.div_ceil(8) || z >= self.nz.div_ceil(8) {
            return None;
        }
        let i = x as usize + self.nx.div_ceil(8) as usize * z as usize;
        self.floor_tiles[i]
            .get()
            .and_then(|(key, bounds, _, bare)| (*key == yielding).then_some((*bounds, *bare)))
    }
    /// Contiguous floor tiles, read lazily in X order. Bounds and row stride
    /// are checked once; cold or differently profiled tiles retain floor_tile's
    /// exact scan. No answer is retained beyond this immutable world view.
    pub fn floor_tile_row(
        &self,
        x: u32,
        z: u32,
        count: usize,
        yielding: [Mat; 2],
    ) -> Option<impl ExactSizeIterator<Item = [u16; 2]> + '_> {
        let width = self.nx.div_ceil(8);
        if x > width || z >= self.nz.div_ceil(8) || count > (width - x) as usize {
            return None;
        }
        let first = x as usize + width as usize * z as usize;
        Some(
            self.floor_tiles[first..first + count]
                .iter()
                .enumerate()
                .map(move |(dx, tile)| match tile.get() {
                    Some((key, bounds, _, _)) if *key == yielding => *bounds,
                    _ => self.floor_tile(x + dx as u32, z, yielding).unwrap(),
                }),
        )
    }
    /// Uniform bare floor across an inclusive column box of prepared tiles.
    /// `None` means the caller must check the exact columns instead.
    pub fn prepared_flat_area(
        &self,
        lo: [i32; 2],
        hi: [i32; 2],
        yielding: [Mat; 2],
    ) -> Option<u16> {
        self.prepared_level_area(lo, hi, yielding, true)
    }
    /// Uniform prepared floor, allowing yielding vegetation above it.
    /// Positive block summaries replace tile reduction; mixed edges stay exact.
    pub fn prepared_level_floor_area(&self, lo: [i32; 2], hi: [i32; 2], yielding: [Mat; 2]) -> Option<u16> {
        self.prepared_level_area(lo, hi, yielding, false)
    }
    fn prepared_level_area(&self, lo: [i32; 2], hi: [i32; 2], yielding: [Mat; 2], bare: bool) -> Option<u16> {
        if lo[0] < 0
            || lo[1] < 0
            || hi[0] < lo[0]
            || hi[1] < lo[1]
            || hi[0] >= self.nx as i32
            || hi[1] >= self.nz as i32
        {
            return None;
        }
        let stride = self.nx.div_ceil(8) as usize;
        let mut level = None;
        let low = lo.map(|n| n as u32 / 8);
        let high = hi.map(|n| n as u32 / 8);
        for bz in low[1] / 4..=high[1] / 4 {
            for bx in low[0] / 4..=high[0] / 4 {
                if let Some(h) = self.prepared_level_block(bx, bz, yielding, bare) {
                    if level.is_some_and(|was| was != h) { return None; }
                    level = Some(h);
                    continue;
                }
                // A mixed outer block says nothing about its queried portion.
                // Preserve the former exact answer at edges and after edits.
                for z in low[1].max(bz*4)..=high[1].min(bz*4+3) {
                    for x in low[0].max(bx*4)..=high[0].min(bx*4+3) {
                        let (key, bounds, clear, _) = self.floor_tiles[x as usize + stride*z as usize].get()?;
                        if *key != yielding { return None; }
                        let h = if bare { (*clear)? }
                            else { if bounds[0] != bounds[1] { return None; } bounds[0] };
                        if level.is_some_and(|was| was != h) { return None; }
                        level = Some(h);
                    }
                }
            }
        }
        level
    }
    /// Highest floor in a prepared box whose columns contain no yielding
    /// material above that floor. A coarse pose may use this bound to prove
    /// its belly clear while retaining exact contacts on uneven terrain.
    pub fn prepared_bare_upper(
        &self,
        lo: [i32; 2],
        hi: [i32; 2],
        yielding: [Mat; 2],
    ) -> Option<u16> {
        self.prepared_upper(lo, hi, yielding, true)
    }
    /// Highest non-yielding floor in a prepared box. This bound cannot prove
    /// the absence of crushable vegetation; it only proves terrain clearance.
    pub fn prepared_floor_upper(
        &self,
        lo: [i32; 2],
        hi: [i32; 2],
        yielding: [Mat; 2],
    ) -> Option<u16> {
        self.prepared_upper(lo, hi, yielding, false)
    }
    fn prepared_upper(
        &self,
        lo: [i32; 2],
        hi: [i32; 2],
        yielding: [Mat; 2],
        require_bare: bool,
    ) -> Option<u16> {
        if lo[0] < 0
            || lo[1] < 0
            || hi[0] < lo[0]
            || hi[1] < lo[1]
            || hi[0] >= self.nx as i32
            || hi[1] >= self.nz as i32
        {
            return None;
        }
        let stride = self.nx.div_ceil(8) as usize;
        let mut high = 0;
        for z in (lo[1] as usize / 8)..=(hi[1] as usize / 8) {
            for x in (lo[0] as usize / 8)..=(hi[0] as usize / 8) {
                let (key, bounds, _, bare) = self.floor_tiles[x + stride * z].get()?;
                if *key != yielding || (require_bare && !bare) {
                    return None;
                }
                high = high.max(bounds[1]);
            }
        }
        Some(high)
    }
    /// Isolated 8x8 per-column floor and yielding-span tile for `Probe`.
    /// Never populates or mutates `floor_tiles` / `floor_prepared`, so cold
    /// `prepared_floor_tile*` branches remain invariant across workers and
    /// `save/load`.
    #[inline]
    pub fn probe_floor_tile(
        &self,
        tx: u32,
        tz: u32,
        yielding: [Mat; 2],
    ) -> Option<&ProbeFloorTile> {
        if tx >= self.nx.div_ceil(8) || tz >= self.nz.div_ceil(8) {
            return None;
        }
        let i = tx as usize + self.nx.div_ceil(8) as usize * tz as usize;
        let tile = self.probe_floor_tiles[i]
            .get_or_init(|| Box::new(self.compute_probe_floor_tile(tx, tz, yielding)));
        (tile.key == yielding).then_some(tile.as_ref())
    }

    /// Thread-safe, isolated per-column `(floor, yielding_span)` lookup for
    /// `Probe`. Returns `None` outside the world; falls back to a stateless
    /// column evaluation when the resident `ProbeFloorTile` carries another
    /// material profile, without evicting it or touching `floor_tiles`.
    #[inline]
    pub fn probe_floor_column(
        &self,
        x: u32,
        z: u32,
        yielding: [Mat; 2],
    ) -> Option<(u16, [u16; 2])> {
        if x >= self.nx || z >= self.nz {
            return None;
        }
        let tx = x / 8;
        let tz = z / 8;
        let i = tx as usize + self.nx.div_ceil(8) as usize * tz as usize;
        let col = ((z & 7) * 8 + (x & 7)) as usize;
        let tile = self.probe_floor_tiles[i]
            .get_or_init(|| Box::new(self.compute_probe_floor_tile(tx, tz, yielding)));
        if tile.key == yielding {
            let span = if (tile.yielding_mask & (1u64 << col)) == 0 {
                [u16::MAX, 0]
            } else {
                tile.spans[col]
            };
            Some((tile.heights[col], span))
        } else {
            Some(self.compute_probe_floor_column(x, z, yielding))
        }
    }

    fn compute_probe_floor_column(&self, x: u32, z: u32, yielding: [Mat; 2]) -> (u16, [u16; 2]) {
        let ceiling = self.column_ceiling(x, z);
        if ceiling == 0 {
            return (0, [u16::MAX, 0]);
        }
        let prepared = self.prepared_floor_tile_detail(x / 8, z / 8, yielding);
        if let Some((bounds, bare)) = prepared {
            if bare || u32::from(bounds[0]) == ceiling {
                return (ceiling as u16, [u16::MAX, 0]);
            }
        }
        let top_y = ceiling - 1;
        if self.solid(x, top_y, z) {
            let top_m = self.material(x, top_y, z);
            if top_m != AIR && !yielding.contains(&top_m) {
                return (ceiling as u16, [u16::MAX, 0]);
            }
        }
        let low = prepared.map_or(0, |(b, _)| u32::from(b[0].saturating_sub(1)));
        let mut floor = 0u16;
        let mut span = [u16::MAX, 0u16];
        if prepared.is_some() || self.batches_material_columns() {
            if low < ceiling {
                let len = (ceiling - low) as usize;
                let mut stack = [AIR; 256];
                let mut heap = Vec::new();
                let materials = if len <= stack.len() {
                    &mut stack[..len]
                } else {
                    heap.resize(len, AIR);
                    heap.as_mut_slice()
                };
                self.column(x, z, low, materials);
                for (dy, &m) in materials.iter().enumerate().rev() {
                    let y32 = low + dy as u32;
                    if m == AIR || !self.solid(x, y32, z) {
                        continue;
                    }
                    let y = y32 as u16;
                    if yielding.contains(&m) {
                        span = [span[0].min(y), span[1].max(y)];
                    } else {
                        floor = y + 1;
                        break;
                    }
                }
            }
        } else {
            let mut cursor = Self::mat_cursor();
            for y in (0..ceiling).rev() {
                if !self.solid(x, y, z) {
                    continue;
                }
                let m = self.material_cached(&mut cursor, x, y, z);
                if m == AIR {
                    continue;
                }
                if yielding.contains(&m) {
                    span = [span[0].min(y as u16), span[1].max(y as u16)];
                } else {
                    floor = y as u16 + 1;
                    break;
                }
            }
        }
        (floor, span)
    }

    fn compute_probe_floor_tile(&self, tx: u32, tz: u32, yielding: [Mat; 2]) -> ProbeFloorTile {
        let prepared = self.prepared_floor_tile_detail(tx, tz, yielding);
        let mut heights = [0u16; 64];
        let mut spans = [[u16::MAX, 0u16]; 64];
        let mut yielding_mask = 0u64;
        let mut has_bounds = false;
        let mut bounds = [u16::MAX, 0u16];
        let x0 = tx * 8;
        let x1 = ((tx + 1) * 8).min(self.nx);
        let z0 = tz * 8;
        let z1 = ((tz + 1) * 8).min(self.nz);
        if let Some((prep_bounds, true)) = prepared {
            for z in z0..z1 {
                let row = ((z - z0) * 8) as usize;
                for x in x0..x1 {
                    heights[row + (x - x0) as usize] = self.column_ceiling(x, z) as u16;
                }
            }
            return ProbeFloorTile {
                key: yielding,
                bounds: prep_bounds,
                yielding_mask: 0,
                heights,
                spans,
            };
        }
        let low = prepared.map_or(0, |(b, _)| u32::from(b[0].saturating_sub(1)));
        let batch_cols = prepared.is_some() || self.batches_material_columns();
        let mut cursor = Self::mat_cursor();
        let mut stack = [AIR; 256];
        let mut heap = Vec::new();
        for z in z0..z1 {
            let row = ((z - z0) * 8) as usize;
            for x in x0..x1 {
                let col = row + (x - x0) as usize;
                let ceiling = self.column_ceiling(x, z);
                if ceiling == 0 {
                    has_bounds = true;
                    bounds[0] = 0;
                    continue;
                }
                if prepared.is_some_and(|(b, _)| u32::from(b[0]) == ceiling) {
                    let h = ceiling as u16;
                    heights[col] = h;
                    has_bounds = true;
                    bounds = [bounds[0].min(h), bounds[1].max(h)];
                    continue;
                }
                let top_y = ceiling - 1;
                if self.solid(x, top_y, z) {
                    let top_m = self.material_cached(&mut cursor, x, top_y, z);
                    if top_m != AIR && !yielding.contains(&top_m) {
                        let h = ceiling as u16;
                        heights[col] = h;
                        has_bounds = true;
                        bounds = [bounds[0].min(h), bounds[1].max(h)];
                        continue;
                    }
                }
                let mut floor = 0u16;
                let mut span = [u16::MAX, 0u16];
                if batch_cols {
                    if low < ceiling {
                        let len = (ceiling - low) as usize;
                        let materials = if len <= stack.len() {
                            &mut stack[..len]
                        } else {
                            heap.resize(len, AIR);
                            heap.as_mut_slice()
                        };
                        self.column(x, z, low, materials);
                        for (dy, &m) in materials.iter().enumerate().rev() {
                            let y32 = low + dy as u32;
                            if m == AIR || !self.solid(x, y32, z) {
                                continue;
                            }
                            let y = y32 as u16;
                            if yielding.contains(&m) {
                                span = [span[0].min(y), span[1].max(y)];
                            } else {
                                floor = y + 1;
                                break;
                            }
                        }
                    }
                } else {
                    for y in (0..ceiling).rev() {
                        if !self.solid(x, y, z) {
                            continue;
                        }
                        let m = self.material_cached(&mut cursor, x, y, z);
                        if m == AIR {
                            continue;
                        }
                        if yielding.contains(&m) {
                            span = [span[0].min(y as u16), span[1].max(y as u16)];
                        } else {
                            floor = y as u16 + 1;
                            break;
                        }
                    }
                }
                heights[col] = floor;
                spans[col] = span;
                if span[0] != u16::MAX {
                    yielding_mask |= 1u64 << col;
                }
                has_bounds = true;
                bounds = [bounds[0].min(floor), bounds[1].max(floor)];
            }
        }
        if !has_bounds {
            bounds = [0, 0];
        }
        ProbeFloorTile {
            key: yielding,
            bounds,
            yielding_mask,
            heights,
            spans,
        }
    }

    fn forget_floor_tile(&mut self, x: u32, z: u32) {
        let i = (x / 8) as usize + self.nx.div_ceil(8) as usize * (z / 8) as usize;
        let _ = self.probe_floor_tiles[i].take();
        let had = self.floor_tiles[i].take().is_some();
        if had || self.floor_prepared.get().is_some() {
            self.dirty_floor_tiles.push(i as u32);
        }
        self.forget_floor_requirements(x, z);
    }
    #[inline]
    pub fn inside(&self, x: u32, y: u32, z: u32) -> bool {
        x < self.nx && y < self.ny && z < self.nz
    }

    /// Лежит ли воксель на **рамке мира**: дно и четыре боковые стенки
    /// (ADR-034). Рамка не копается: правка в неё отбрасывается
    /// на постановке в очередь, как правка за пределы мира.
    ///
    /// Потолка сверху у рамки нет — там воздух, и снять его нечем.
    ///
    /// Это не служебный материал, а правило очереди: материал рамки
    /// остаётся тем, что дал генератор, и в хеш мира она не входит
    /// отдельно. Заземление в каскаде (`collapse`) идёт по дну мира,
    /// и рамка гарантирует, что дно на месте.
    ///
    /// Нашлось на ребре 0.1 м (ADR-227): шар копателя радиусом в метр
    /// стал десятью вокселями и, дойдя до дна, снимал у мира диск
    /// в два метра. Колонки под ним оставались без пола, нав-клетка —
    /// без единого уровня, и юнит на дне шахты висел в воздухе,
    /// не падая и не стоя. На ребре 0.5 м тот же шар в две клетки
    /// снимал у дна один воксель, и соседние столбы клетки держали пол.
    #[inline]
    pub fn on_frame(&self, x: u32, y: u32, z: u32) -> bool {
        y == 0 || x == 0 || z == 0 || x + 1 == self.nx || z + 1 == self.nz
    }

    #[inline]
    fn chunk_index(&self, x: u32, y: u32, z: u32) -> usize {
        let (a, b, c) = (x / CS as u32, y / CS as u32, z / CS as u32);
        ((c * self.cy + b) * self.cx + a) as usize
    }

    /// Занят ли воксель. Читает битовый объём, а не материал: это
    /// то, чем пользуются навигация, связность и марш.
    #[inline]
    pub fn solid(&self, x: u32, y: u32, z: u32) -> bool {
        if !self.inside(x, y, z) {
            return false;
        }
        self.word_at(x >> 6, y, z) & (1u64 << (x & 63)) != 0
    }

    /// A complete aligned word. Rows outside the world read as air.
    #[inline]
    pub fn occupancy_word(&self, xw: u32, y: u32, z: u32) -> u64 {
        if xw >= self.wx || y >= self.ny || z >= self.nz {
            return 0;
        }
        self.word_at(xw, y, z)
    }

    #[inline]
    pub(crate) fn fill_chunk_cols(&self, chunk: [u32; 3], cols: &mut [u32]) {
        self.bits.fill_chunk_cols(
            chunk,
            [self.nx, self.ny, self.nz],
            self.wx as usize,
            cols,
        );
    }

    #[inline]
    fn word_at(&self, xw: u32, y: u32, z: u32) -> u64 {
        self.bits.word(
            xw as usize,
            y as usize,
            z as usize,
            self.wx as usize,
            self.nz as usize,
        )
    }

    /// До 64 вокселей занятости подряд вдоль `+X`, начиная с `x`:
    /// бит `i` — воксел `x + i`. Всё за краем мира и дальше `n` — ноль,
    /// ровно как у [`World::solid`].
    ///
    /// Нужен тому, кто читает столб по многу раз. Навигация сканирует
    /// клетку в `step` колонок и прежде спрашивала каждый их воксел
    /// отдельно; словом она берёт весь ряд клетки разом, и обращений
    /// к объёму становится в `step` раз меньше (ADR-228).
    #[inline]
    pub fn solid_bits(&self, x: u32, y: u32, z: u32, n: u32) -> u64 {
        if x >= self.nx || y >= self.ny || z >= self.nz || n == 0 {
            return 0;
        }
        let sh = x & 63;
        let lo = self.word_at(x >> 6, y, z) >> sh;
        let hi = if sh != 0 && (x >> 6) + 1 < self.wx {
            self.word_at((x >> 6) + 1, y, z) << (64 - sh)
        } else {
            0
        };
        let v = lo | hi;
        let keep = n.min(64).min(self.nx - x);
        if keep >= 64 {
            v
        } else {
            v & ((1u64 << keep) - 1)
        }
    }

    /// Any occupied voxel in the inclusive box. Outside-world voxels are
    /// empty, exactly as for `solid`; inverted boxes are empty as well.
    /// The current bit volume is read directly, including same-tick edits.
    #[inline]
    pub fn any_solid_box(&self, lo: [u32; 3], hi: [u32; 3]) -> bool {
        let size = [self.nx, self.ny, self.nz];
        if (0..3).any(|a| lo[a] >= size[a] || lo[a] > hi[a]) {
            return false;
        }
        let hi = [0, 1, 2].map(|a| hi[a].min(size[a] - 1));
        self.bits
            .any_solid_box(lo, hi, self.wx as usize, self.nz as usize)
    }

    /// Материал воксела. Тронутый чанк — из слоя изменений, нетронутый —
    /// из генератора.
    /// Курсор материала: помнит последний чанк и его начало.
    ///
    /// **Деления — вот что стоит дорого.** `material` считает индекс
    /// чанка тремя делениями на его сторону и местные координаты тремя
    /// остатками, то есть шесть делений на каждый спрошенный воксель.
    /// Раскраска рельефа спрашивает материал у каждого воксела каждой
    /// грани чанка, и почти все эти воксели лежат в **одном и том же**
    /// чанке. Курсор пересчитывает индекс только при выходе за его
    /// границы. Замер, правда, показал, что не деления были дороги —
    /// но курсор ничего не стоит и остался.
    pub fn mat_cursor() -> MatCursor {
        MatCursor {
            ci: 0,
            ox: 0,
            oy: 0,
            oz: 0,
            valid: false,
        }
    }

    /// Материал с курсором. Ответ **тот же до бита**, что у
    /// [`World::material`]: это ускорение, а не приближение.
    pub fn material_cached(&self, c: &mut MatCursor, x: u32, y: u32, z: u32) -> Mat {
        if !self.solid(x, y, z) {
            return AIR;
        }
        let cs = CS as u32;
        if !c.valid
            || x < c.ox
            || x - c.ox >= cs
            || y < c.oy
            || y - c.oy >= cs
            || z < c.oz
            || z - c.oz >= cs
        {
            let (a, b, d) = (x / cs, y / cs, z / cs);
            c.ci = ((d * self.cy + b) * self.cx + a) as usize;
            c.ox = a * cs;
            c.oy = b * cs;
            c.oz = d * cs;
            c.valid = true;
        }
        match &self.chunks[c.ci] {
            Some(k) => k.get(
                (x - c.ox) as usize,
                (y - c.oy) as usize,
                (z - c.oz) as usize,
            ),
            None => self.gen.material(x, y, z),
        }
    }

    pub fn material(&self, x: u32, y: u32, z: u32) -> Mat {
        // Occupancy is exact for the committed generator/chunk overlay. Air
        // needs neither palette decoding nor a procedural terrain evaluation.
        // Pending edits become visible only when apply updates both layers.
        if !self.solid(x, y, z) {
            return AIR;
        }
        match &self.chunks[self.chunk_index(x, y, z)] {
            Some(c) => c.get(
                (x % CS as u32) as usize,
                (y % CS as u32) as usize,
                (z % CS as u32) as usize,
            ),
            None => self.gen.material(x, y, z),
        }
    }

    /// Exact column from the procedural layer overlaid by edited chunks.
    /// Queries outside the world return air, just like `material`.
    pub fn column(&self, x: u32, z: u32, y0: u32, out: &mut [Mat]) {
        out.fill(AIR);
        if x >= self.nx || z >= self.nz || y0 >= self.ny {
            return;
        }
        let n = out.len().min((self.ny - y0) as usize);
        let mut offset = 0;
        while offset < n {
            let y = y0 + offset as u32;
            let count = (CS - y as usize % CS).min(n - offset);
            if let Some(chunk) = &self.chunks[self.chunk_index(x, y, z)] {
                for (dy, dst) in out[offset..offset + count].iter_mut().enumerate() {
                    *dst = chunk.get(x as usize % CS, y as usize % CS + dy, z as usize % CS);
                }
                offset += count;
            } else {
                // Evaluate only pristine spans, once across adjacent pristine
                // chunks. An edited chunk owns its whole material column;
                // evaluating the generator under it is discarded work.
                let start = offset;
                offset += count;
                while offset < n {
                    let next_y = y0 + offset as u32;
                    if self.chunks[self.chunk_index(x, next_y, z)].is_some() {
                        break;
                    }
                    offset += (CS - next_y as usize % CS).min(n - offset);
                }
                self.gen
                    .column(x, z, y0 + start as u32, &mut out[start..offset]);
            }
        }
    }

    /// Whether the procedural source opts into column-based material queries.
    pub fn batches_material_columns(&self) -> bool {
        self.gen.batches_columns()
    }

    /// Exact bounded X/Y plane. Edited chunks copy packed X runs; pristine
    /// spans evaluate the generator once per column, never underneath edits.
    pub fn material_plane(
        &self,
        min: [u32; 3],
        width: usize,
        height: usize,
        stride: usize,
        out: &mut [Mat],
    ) {
        assert!(width > 0 && width <= 64 && height > 0 && height <= 64);
        assert!(stride >= width && out.len() >= (height - 1) * stride + width);
        assert!(
            min[0] + width as u32 <= self.nx
                && min[1] + height as u32 <= self.ny
                && min[2] < self.nz
        );
        let mut column = [AIR; 64];
        let mut dx = 0;
        while dx < width {
            let x = min[0] + dx as u32;
            let run = (CS - x as usize % CS).min(width - dx);
            let mut dy = 0;
            while dy < height {
                let y = min[1] + dy as u32;
                let rows = (CS - y as usize % CS).min(height - dy);
                if let Some(chunk) = &self.chunks[self.chunk_index(x, y, min[2])] {
                    for row in 0..rows {
                        let start = (dy + row) * stride + dx;
                        chunk.copy_row(
                            x as usize % CS,
                            y as usize % CS + row,
                            min[2] as usize % CS,
                            &mut out[start..start + run],
                        );
                    }
                    dy += rows;
                } else {
                    let start = dy;
                    dy += rows;
                    while dy < height {
                        let next = min[1] + dy as u32;
                        if self.chunks[self.chunk_index(x, next, min[2])].is_some() {
                            break;
                        }
                        dy += (CS - next as usize % CS).min(height - dy);
                    }
                    for col in 0..run {
                        self.gen.column(
                            x + col as u32,
                            min[2],
                            min[1] + start as u32,
                            &mut column[..dy - start],
                        );
                        for row in start..dy {
                            out[row * stride + dx + col] = column[row - start];
                        }
                    }
                }
            }
            dx += run;
        }
    }

    /// Certify a uniform box without generating its pristine voxels. Edited
    /// portions must match the generator's certificate in their packed data.
    /// Unknown and out-of-world regions retain the ordinary exact reader.
    pub fn uniform_box(&self, min: [u32; 3], max: [u32; 3]) -> Option<Mat> {
        let size = [self.nx, self.ny, self.nz];
        if (0..3).any(|a| min[a] >= max[a] || max[a] > size[a]) {
            return None;
        }
        let material = self.gen.uniform_box(min, max)?;
        for z in min[2] / CS as u32..=(max[2] - 1) / CS as u32 {
            for y in min[1] / CS as u32..=(max[1] - 1) / CS as u32 {
                for x in min[0] / CS as u32..=(max[0] - 1) / CS as u32 {
                    let origin = [x, y, z].map(|v| v * CS as u32);
                    if let Some(chunk) =
                        &self.chunks[self.chunk_index(origin[0], origin[1], origin[2])]
                    {
                        let lo = std::array::from_fn(|a| min[a].saturating_sub(origin[a]) as usize);
                        let hi =
                            std::array::from_fn(|a| (max[a] - origin[a]).min(CS as u32) as usize);
                        if !chunk.box_is_material(lo, hi, material) {
                            return None;
                        }
                    }
                }
            }
        }
        Some(material)
    }

    /// Certify a single material with arbitrary air holes, including committed
    /// edits. Unknown procedural content retains the ordinary material reader.
    pub fn box_is_material_or_air(&self, min: [u32; 3], max: [u32; 3], mat: Mat) -> bool {
        let size = [self.nx, self.ny, self.nz];
        if (0..3).any(|a| min[a] >= max[a] || max[a] > size[a]) {
            return false;
        }
        let mut procedural = None;
        for z in min[2] / CS as u32..=(max[2] - 1) / CS as u32 {
            for y in min[1] / CS as u32..=(max[1] - 1) / CS as u32 {
                for x in min[0] / CS as u32..=(max[0] - 1) / CS as u32 {
                    let origin = [x, y, z].map(|v| v * CS as u32);
                    if let Some(chunk) =
                        &self.chunks[self.chunk_index(origin[0], origin[1], origin[2])]
                    {
                        let lo = std::array::from_fn(|a| min[a].saturating_sub(origin[a]) as usize);
                        let hi =
                            std::array::from_fn(|a| (max[a] - origin[a]).min(CS as u32) as usize);
                        if !chunk.box_is_material_or_air(lo, hi, mat) {
                            return false;
                        }
                    } else if !*procedural.get_or_insert_with(|| {
                        self.gen
                            .uniform_box(min, max)
                            .is_some_and(|m| m == AIR || m == mat)
                    }) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Conservative live material set. Edited chunk palettes can retain old
    /// entries: these only weaken the proof, never hide a live material.
    pub fn material_candidates(&self, min: [u32; 3], max: [u32; 3]) -> Option<Vec<Mat>> {
        let size = [self.nx, self.ny, self.nz];
        if (0..3).any(|a| min[a] >= max[a] || max[a] > size[a]) {
            return None;
        }
        let mut materials = self.gen.material_candidates(min, max)?;
        let first = min.map(|v| (v / CS as u32) as usize);
        let end = max.map(|v| ((v - 1) / CS as u32 + 1) as usize);
        // Short palette lists keep the original append path. Promote only
        // when actual duplicated entries justify a full u16 membership set,
        // not merely because the query covers many mostly pristine chunks.
        let mut seen: Option<Box<[u64; 1024]>> = None;
        for z in first[2]..end[2] {
            for y in first[1]..end[1] {
                let start = (z * self.cy as usize + y) * self.cx as usize;
                for chunk in self.chunks[start + first[0]..start + end[0]]
                    .iter()
                    .flatten()
                {
                    let palette = chunk.material_candidates();
                    if seen.is_none() && materials.len() + palette.len() > 512 {
                        let mut bits = Box::new([0u64; 1024]);
                        for &mat in &materials {
                            bits[usize::from(mat) / 64] |= 1u64 << (mat % 64);
                        }
                        materials.clear();
                        seen = Some(bits);
                    }
                    if let Some(bits) = seen.as_mut() {
                        for &mat in palette {
                            bits[usize::from(mat) / 64] |= 1u64 << (mat % 64);
                        }
                    } else {
                        materials.extend_from_slice(palette);
                    }
                }
            }
        }
        if let Some(bits) = seen {
            for (word, mut present) in bits.iter().copied().enumerate() {
                while present != 0 {
                    materials.push((word * 64 + present.trailing_zeros() as usize) as Mat);
                    present &= present - 1;
                }
            }
        } else {
            materials.sort_unstable();
            materials.dedup();
        }
        Some(materials)
    }

    pub fn soil_height(&self, x: u32, z: u32) -> Option<u32> {
        if x >= self.nx || z >= self.nz {
            return None;
        }
        self.gen.soil_height(x, z)
    }

    /// Restore the authored map without rebuilding untouched occupancy.
    /// When the edit log is complete, only changed cells need restoring;
    /// otherwise the materialized chunk columns take the full path. Existing
    /// immutable snapshots retain their old edited chunks through Arc.
    pub fn restore_pristine(&mut self) {
        self.restore_columns(&[]);
    }

    /// Replace the authored generator at an editor/reset boundary. Every
    /// changed procedural column must lie in a supplied half-open XZ area.
    /// Dimensions are unchanged; previous runtime edits are discarded too.
    pub fn reset_generator_regions(
        &mut self,
        generator: Box<dyn Generator + Send + Sync>,
        areas: &[([i32; 2], [i32; 2])],
    ) {
        self.gen = Arc::from(generator);
        self.restore_columns(areas);
    }

    fn restore_columns(&mut self, areas: &[([i32; 2], [i32; 2])]) {
        if areas.is_empty() {
            if let Some(mut positions) = self.reset_dirty.take() {
                self.restore_sparse_positions(&mut positions);
                positions.clear();
                self.reset_dirty = Some(positions);
                self.finish_reset();
                return;
            }
        }
        // None means authored geometry changed through the whole height;
        // otherwise only these previously edited Y chunks need rebuilding.
        let mut columns: std::collections::BTreeMap<(u32, u32), Option<Vec<u32>>> =
            std::collections::BTreeMap::new();
        for &(lo, hi) in areas {
            let lo = [
                lo[0].clamp(0, self.nx as i32) as u32,
                lo[1].clamp(0, self.nz as i32) as u32,
            ];
            let hi = [
                hi[0].clamp(0, self.nx as i32) as u32,
                hi[1].clamp(0, self.nz as i32) as u32,
            ];
            if lo[0] >= hi[0] || lo[1] >= hi[1] {
                continue;
            }
            for z in lo[1] / CS as u32..hi[1].div_ceil(CS as u32) {
                for x in lo[0] / CS as u32..hi[0].div_ceil(CS as u32) {
                    columns.insert((x, z), None);
                }
            }
        }
        for ci in std::mem::take(&mut self.touched_indices) {
            if self.chunks[ci as usize].take().is_some() {
                if let Some(chunks) = columns
                    .entry((ci % self.cx, ci / (self.cx * self.cy)))
                    .or_insert_with(|| Some(Vec::new()))
                {
                    chunks.push(ci / self.cx % self.cy);
                }
            }
        }
        let mut column = vec![AIR; self.ny as usize];
        let mut rows = vec![0u32; self.ny as usize];
        for ((cx, cz), changed_y) in columns {
            for z in (cz * CS as u32..((cz + 1) * CS as u32).min(self.nz)).step_by(8) {
                for x in (cx * CS as u32..((cx + 1) * CS as u32).min(self.nx)).step_by(8) {
                    self.forget_floor_tile(x, z);
                }
            }
            let x0 = cx * CS as u32;
            let x1 = ((cx + 1) * CS as u32).min(self.nx);
            let shift = x0 % 64;
            let mask = ((1u64 << (x1 - x0)) - 1) << shift;
            let full_height = changed_y.is_none();
            let segments = if let Some(mut chunks) = changed_y {
                chunks.sort_unstable();
                chunks.dedup();
                chunks
                    .into_iter()
                    .map(|cy| (cy * CS as u32, ((cy + 1) * CS as u32).min(self.ny)))
                    .collect::<Vec<_>>()
            } else {
                vec![(0, self.ny)]
            };
            for z in cz * CS as u32..((cz + 1) * CS as u32).min(self.nz) {
                rows.fill(0);
                for x in x0..x1 {
                    for &(y0, y1) in &segments {
                        self.gen
                            .column(x, z, y0, &mut column[y0 as usize..y1 as usize]);
                        for (row, &m) in rows[y0 as usize..y1 as usize]
                            .iter_mut()
                            .zip(&column[y0 as usize..y1 as usize])
                        {
                            *row |= u32::from(m != AIR) << (x - x0);
                        }
                    }
                    if full_height {
                        let top = column
                            .iter()
                            .rposition(|&m| m != AIR)
                            .map_or(0, |y| y as u16 + 1);
                        self.ceiling[x as usize + self.nx as usize * z as usize] = top;
                    }
                }
                // A chunk's 32 X cells share half of one occupancy word.
                // Commit each row once, preserving its neighbouring half.
                let xw = (x0 >> 6) as usize;
                for &(y0, y1) in &segments {
                    for y in y0..y1 {
                        // A generator reset may cover full height including
                        // unchanged air and bedrock. Keep common pages shared
                        // and recompact pages that return to uniform.
                        self.bits.update_word_masked(
                            xw,
                            y as usize,
                            z as usize,
                            mask,
                            u64::from(rows[y as usize]) << shift,
                            self.wx as usize,
                            self.nz as usize,
                        );
                    }
                }
                if !full_height {
                    // The edited layer might contain the old or the new
                    // surface. If the old top was above all restored layers,
                    // no edit could move it; otherwise nothing is solid above
                    // the highest restored layer, so the search starts there.
                    let highest_restored = segments.last().unwrap().1;
                    let mut pending = 0u32;
                    for x in x0..x1 {
                        if u32::from(self.ceiling[x as usize + self.nx as usize * z as usize])
                            <= highest_restored
                        {
                            pending |= 1 << (x - x0);
                        }
                    }
                    for y in (0..highest_restored).rev() {
                        let word = self.word_at(x0 >> 6, y, z);
                        let mut fresh = ((word & mask) >> shift) as u32 & pending;
                        while fresh != 0 {
                            let bit = fresh.trailing_zeros();
                            fresh &= fresh - 1;
                            pending &= !(1 << bit);
                            let x = x0 + bit;
                            self.ceiling[x as usize + self.nx as usize * z as usize] =
                                (y + 1) as u16;
                        }
                        if pending == 0 {
                            break;
                        }
                    }
                    while pending != 0 {
                        let bit = pending.trailing_zeros();
                        pending &= pending - 1;
                        let x = x0 + bit;
                        self.ceiling[x as usize + self.nx as usize * z as usize] = 0;
                    }
                }
            }
        }
        self.reset_dirty = Some(Vec::new());
        self.finish_reset();
    }

    fn restore_sparse_positions(&mut self, positions: &mut Vec<[u32; 3]>) {
        positions.sort_unstable_by_key(|&[x, y, z]| (x, z, y));
        positions.dedup();
        let mut column = None;
        for &[x, y, z] in positions.iter() {
            if column != Some((x, z)) {
                if let Some((old_x, old_z)) = column {
                    self.refresh_ceiling(old_x, old_z);
                }
                column = Some((x, z));
            }
            let ci = self.chunk_index(x, y, z);
            self.chunks[ci] = None;
            self.touched_indices.remove(&(ci as u32));
            self.chunk_epoch[ci] = self.chunk_epoch[ci].wrapping_add(1);
            let solid = self.gen.material(x, y, z) != AIR;
            self.bits
                .set_bit(x, y, z, solid, self.wx as usize, self.nz as usize);
        }
        if let Some((x, z)) = column {
            self.refresh_ceiling(x, z);
        }
    }

    fn refresh_ceiling(&mut self, x: u32, z: u32) {
        self.forget_floor_tile(x, z);
        let top =
            self.bits
                .column_top_below(x, z, self.ny, self.wx as usize, self.nz as usize);
        self.ceiling[x as usize + self.nx as usize * z as usize] = top as u16;
    }

    fn finish_reset(&mut self) {
        self.queue.clear();
        self.transfers.clear();
        self.pending_digs.clear();
        self.pending_transfer_digs.clear();
        self.pending_transfer_digs_count = 0;
        self.pending_cell_edits.reset_keeping_retired_pages();
        self.applied_in_tick = 0;
        self.examined_in_tick = 0;
        self.applied.clear();
        self.taken.clear();
        self.completed.clear();
        self.defer_buf.clear();
        self.published_queued = None;
        self.materialized = 0;
        self.materialized_in_tick = 0;
        self.in_tick = false;
        self.mutation_epoch = self.mutation_epoch.wrapping_add(1);
        self.flush_epoch = self.flush_epoch.wrapping_add(1);
        for e in &mut self.chunk_epoch {
            *e = e.wrapping_add(1);
        }
    }

    /// Материализовать чанк из генератора — цена первой правки в нём.
    fn materialize(&mut self, ci: usize) {
        if self.chunks[ci].is_some() {
            return;
        }
        self.chunks[ci] = Some(Arc::new(self.build_chunk(ci)));
        self.touched_indices.insert(ci as u32);
        self.materialized += 1;
    }

    /// Номер чанка, в котором лежит воксель внутри мира.
    pub fn chunk_of(&self, x: u32, y: u32, z: u32) -> Option<usize> {
        self.inside(x, y, z).then(|| self.chunk_index(x, y, z))
    }

    /// Чанк ещё не тронут: его содержимое отдаёт генератор.
    pub fn chunk_fresh(&self, ci: usize) -> bool {
        self.chunks[ci].is_none()
    }

    /// Чанк таким, каким его даёт генератор: чистая функция генератора,
    /// поэтому строить его можно на любом потоке, а ставить —
    /// [`World::install_chunk`] (ADR-681).
    pub fn build_chunk(&self, ci: usize) -> Paletted {
        let a = (ci as u32) % self.cx;
        let b = ((ci as u32) / self.cx) % self.cy;
        let c = (ci as u32) / (self.cx * self.cy);
        let (ox, oy, oz) = (a * CS as u32, b * CS as u32, c * CS as u32);
        let lo = [ox, oy, oz];
        let hi = lo.map(|a| a + CS as u32);
        if hi[0] <= self.nx && hi[1] <= self.ny && hi[2] <= self.nz {
            if let Some(material) = self.gen.uniform_chunk(lo, hi) {
                return Paletted::uniform(material);
            }
        }
        let mut p = Paletted::new();
        // Обход колоночный, а не послойный: всё, что зависит только от
        // `(x, z)`, генератор считает один раз на колонку вместо `CS` раз
        // (ADR-114). Палитра при этом набирается в другом порядке, но её
        // порядок не наблюдаем — итоговый набор материалов, а значит и
        // размер, и число расширений, от него не зависят.
        let mut col = [AIR; CS];
        for lz in 0..CS as u32 {
            for lx in 0..CS as u32 {
                let (x, z) = (ox + lx, oz + lz);
                if x >= self.nx || z >= self.nz {
                    continue;
                }
                self.gen.column(x, z, oy, &mut col);
                for (ly, &m) in col.iter().enumerate() {
                    if m != AIR && (oy + ly as u32) < self.ny {
                        p.set(lx as usize, ly, lz as usize, m);
                    }
                }
            }
        }
        p
    }

    /// Поставить чанк, построенный заранее [`World::build_chunk`]
    /// (ADR-681). Тронутый чанк не заменяется. Идёт в счёт построенных
    /// чанков, но не в потолок материализаций дренажа: этот потолок
    /// бережёт тик от построения в очереди, а заранее строит и
    /// ограничивает своим потолком тот, кто ставит.
    pub fn install_chunk(&mut self, ci: usize, chunk: Paletted) {
        if self.chunks[ci].is_none() {
            self.chunks[ci] = Some(Arc::new(chunk));
            self.touched_indices.insert(ci as u32);
            self.materialized += 1;
        }
    }

    /// Поставить правку в очередь. Потолок применяется при дренаже,
    /// а не здесь: очередь не имеет длины по построению — иначе приказ
    /// молча терялся бы.
    ///
    /// Правка за пределы мира и правка в рамку (ADR-034) отбрасываются
    /// здесь же: они не заняли бы ни воксела, а очередь и просмотр
    /// при дренаже заняли бы.
    pub fn queue_edit(&mut self, e: Edit) {
        if self.inside(e.x, e.y, e.z) && !self.on_frame(e.x, e.y, e.z) {
            self.remember_dig(e);
            self.remember_cell_edit(e, false);
            self.queue.push_back(e);
        }
    }

    /// Поставить передачу материи между миром и телом (ADR-431): её
    /// дренаж берёт раньше приказов и целиком. Рамка и то, что вне
    /// мира, отбрасываются, как у приказа.
    pub fn queue_transfer(&mut self, e: Edit) {
        if self.inside(e.x, e.y, e.z) && !self.on_frame(e.x, e.y, e.z) {
            self.remember_dig(e);
            self.remember_transfer_dig(e);
            self.remember_cell_edit(e, true);
            self.transfers.push_back(e);
        }
    }

    pub fn queue_dig(&mut self, x: u32, y: u32, z: u32) {
        self.queue_edit(Edit::dig(x, y, z));
    }

    /// Снять воксель **за счёт названного слота**. Материал, который
    /// там был, попадёт в [`World::taken`], и экономика начислит его
    /// заказчику.
    pub fn queue_dig_by(&mut self, x: u32, y: u32, z: u32, by: u32) {
        self.queue_edit(Edit {
            x,
            y,
            z,
            mat: AIR,
            by,
        });
    }

    pub fn queued(&self) -> usize {
        self.published_queued
            .unwrap_or(self.queue.len() + self.transfers.len())
    }

    #[inline]
    pub fn set_published_queued(&mut self, queued: Option<usize>) {
        self.published_queued = queued;
    }

    /// Edits waiting in the queue, in drain order; transfers apart.
    pub fn queued_edits(&self) -> impl Iterator<Item = &Edit> + '_ {
        self.queue.iter()
    }

    /// The chunk and the voxel within it that a queued dig is counted at.
    fn dig_key(&self, x: u32, y: u32, z: u32) -> (usize, usize) {
        let cs = CS as u32;
        (
            self.chunk_index(x, y, z),
            (((z % cs) * cs + y % cs) * cs + x % cs) as usize,
        )
    }
    fn remember_dig(&mut self, e: Edit) {
        if e.mat == AIR {
            let key = self.dig_key(e.x, e.y, e.z);
            self.pending_digs.add(key);
        }
    }
    fn remember_transfer_dig(&mut self, e: Edit) {
        if e.mat == AIR {
            let key = self.dig_key(e.x, e.y, e.z);
            self.pending_transfer_digs.add(key);
            self.pending_transfer_digs_count += 1;
        }
    }
    fn forget_dig(&mut self, e: Edit) {
        if e.mat == AIR {
            let key = self.dig_key(e.x, e.y, e.z);
            self.pending_digs.remove(key);
        }
    }
    fn forget_transfer_dig(&mut self, e: Edit) {
        if e.mat == AIR {
            let key = self.dig_key(e.x, e.y, e.z);
            self.pending_transfer_digs.remove(key);
            self.pending_transfer_digs_count = self.pending_transfer_digs_count.saturating_sub(1);
        }
    }
    #[inline]
    fn remember_cell_edit(&mut self, e: Edit, is_transfer: bool) {
        self.pending_cell_edits.trash.step(2);
        let pe = CompactPendingEdit {
            mat: e.mat,
            expected: e.expected_material(),
        };
        let key = self.dig_key(e.x, e.y, e.z);
        if let (Some(cell), trash) = self.pending_cell_edits.get_mut_and_trash(key) {
            cell.push(pe, is_transfer, trash);
        } else {
            let base = self.material(e.x, e.y, e.z);
            let mut cell = CellPendingEdits::new(base);
            cell.push(pe, is_transfer, &mut self.pending_cell_edits.trash);
            self.pending_cell_edits.insert_new(key, cell);
        }
    }
    #[inline]
    fn forget_cell_edit(&mut self, e: Edit, is_transfer: bool) {
        self.pending_cell_edits.trash.step(2);
        let key = self.dig_key(e.x, e.y, e.z);
        let popped = self.pending_cell_edits.pop_and_prune(key, is_transfer);
        debug_assert_eq!(
            popped,
            Some(CompactPendingEdit {
                mat: e.mat,
                expected: e.expected_material(),
            })
        );
    }
    #[cfg(test)]
    pub(crate) fn has_pending_retired_pages_for_test(&self) -> bool {
        self.pending_cell_edits.trash.head.is_some()
    }
    #[cfg(test)]
    pub(crate) fn max_pending_reclaimed_per_op_for_test(&self) -> usize {
        self.pending_cell_edits.trash.max_reclaimed_per_op
    }
    #[cfg(test)]
    pub(crate) fn total_pending_reclaimed_pages_for_test(&self) -> usize {
        self.pending_cell_edits.trash.total_reclaimed
    }
    fn rebuild_pending_digs(&mut self) {
        self.pending_digs.clear();
        self.pending_transfer_digs.clear();
        self.pending_transfer_digs_count = 0;
        self.pending_cell_edits.reset_keeping_retired_pages();
        let digs: Vec<(usize, usize)> = self
            .queue
            .iter()
            .chain(&self.transfers)
            .filter(|e| e.mat == AIR)
            .map(|e| self.dig_key(e.x, e.y, e.z))
            .collect();
        for key in digs {
            self.pending_digs.add(key);
        }
        let transfer_digs: Vec<(usize, usize)> = self
            .transfers
            .iter()
            .filter(|e| e.mat == AIR)
            .chain(
                self.queue
                    .iter()
                    .filter(|e| e.mat == AIR && e.by == LEGACY_BODY_SOURCE_BY),
            )
            .map(|e| self.dig_key(e.x, e.y, e.z))
            .collect();
        self.pending_transfer_digs_count = transfer_digs.len();
        for key in transfer_digs {
            self.pending_transfer_digs.add(key);
        }
        let transfer_edits: Vec<Edit> = self.transfers.iter().copied().collect();
        for e in transfer_edits {
            self.remember_cell_edit(e, true);
        }
        let queue_edits: Vec<Edit> = self.queue.iter().copied().collect();
        for e in queue_edits {
            self.remember_cell_edit(e, false);
        }
    }
    /// A removal already waits in either queue. Live material is unchanged
    /// until drain, but another producer must wait instead of paying twice.
    pub fn has_pending_dig(&self, x: u32, y: u32, z: u32) -> bool {
        self.inside(x, y, z) && self.pending_digs.contains(self.dig_key(x, y, z))
    }

    /// A new transfer must not overtake an earlier request for this cell,
    /// even a fill or a remove/refill pair with the original final material.
    #[inline]
    pub fn has_pending_edit_at(&self, x: u32, y: u32, z: u32) -> bool {
        self.inside(x, y, z) && self.pending_cell_edits.get(self.dig_key(x, y, z)).is_some()
    }

    #[inline]
    pub fn has_pending_edits(&self) -> bool {
        !self.queue.is_empty() || !self.transfers.is_empty()
    }

    /// Projected material of `(x, y, z)` in worst-case O(1) after draining all
    /// currently queued `transfers` (first, ADR-431) followed by `queue` (FIFO),
    /// matching [`Self::take`] semantics regardless of per-cell backlog depth.
    #[inline]
    pub fn projected_material(&self, x: u32, y: u32, z: u32) -> Mat {
        if !self.inside(x, y, z) {
            return AIR;
        }
        self.pending_cell_edits
            .get(self.dig_key(x, y, z))
            .map_or_else(|| self.material(x, y, z), |cell| cell.projected)
    }

    /// Projected occupancy of `(x, y, z)` in worst-case O(1) after draining all
    /// currently queued `transfers` and `queue` edits.
    #[inline]
    pub fn projected_solid(&self, x: u32, y: u32, z: u32) -> bool {
        if !self.inside(x, y, z) {
            return false;
        }
        self.pending_cell_edits
            .get(self.dig_key(x, y, z))
            .map_or_else(|| self.solid(x, y, z), |cell| cell.projected != AIR)
    }

    /// True if `(x, y, z)` is already empty (`AIR`) right now OR will be empty
    /// (`AIR`) after draining currently queued `transfers` and `queue` edits.
    #[inline]
    pub fn will_clear_after_pending_digs(&self, x: u32, y: u32, z: u32) -> bool {
        !self.solid(x, y, z) || !self.projected_solid(x, y, z)
    }

    /// Tag queued unconditional `NOBODY` removals at active unfallen body
    /// origin cells in place when restoring a pre-ADR-431 (`version < 41`)
    /// snapshot. Strict FIFO order of `queue` is preserved (crushed supports
    /// queued ahead of a tearing plate still drain before the plate's source
    /// digs, including when fresh-chunk materialization caps defer earlier
    /// edits), and the `Edit::by` tag round-trips identically across modern
    /// v75 re-saves (`save_edits` preserves `by`; `take` normalizes it back to
    /// `NOBODY`).
    pub fn tag_legacy_body_source_digs(
        &mut self,
        origin_cells: &std::collections::BTreeSet<[u32; 3]>,
    ) {
        if origin_cells.is_empty() || self.queue.is_empty() {
            return;
        }
        let mut needed = origin_cells.clone();
        let mut tagged = Vec::new();
        for e in self.queue.iter_mut().rev() {
            if e.mat == AIR && e.by == NOBODY && needed.remove(&[e.x, e.y, e.z]) {
                e.by = LEGACY_BODY_SOURCE_BY;
                tagged.push(*e);
            }
        }
        for e in tagged {
            self.remember_transfer_dig(e);
        }
    }

    pub fn has_pending_transfer_source_removals(&self) -> bool {
        self.pending_transfer_digs_count > 0
    }

    /// A body/world transfer removal waits in `transfers` (ADR-431) or as an
    /// in-place tagged pre-v41 legacy body source removal in `queue`.
    pub fn has_pending_transfer_dig(&self, x: u32, y: u32, z: u32) -> bool {
        self.pending_transfer_digs_count > 0
            && self.inside(x, y, z)
            && self.pending_transfer_digs.contains(self.dig_key(x, y, z))
    }

    /// Record any cells with non-AIR fills still waiting in `queue` or `transfers`.
    pub fn collect_pending_fills(&self, out: &mut std::collections::BTreeSet<[u32; 3]>) {
        if self.queue.is_empty() && self.transfers.is_empty() {
            return;
        }
        for e in self.queue.iter().chain(&self.transfers) {
            if e.mat != AIR {
                out.insert([e.x, e.y, e.z]);
            }
        }
    }

    /// Передачи между миром и телом, ждущие дренажа (ADR-431).
    pub fn transfers_queued(&self) -> usize {
        self.transfers.len()
    }

    /// Сами ждущие передачи, в порядке дренажа: клетка, которую снимет
    /// передача, уже отдана телу или осыпи (ADR-439).
    pub fn transfers(&self) -> impl Iterator<Item = &Edit> + '_ {
        self.transfers.iter()
    }

    /// Дренаж очереди в пределах потолка. Возвращает статистику;
    /// сам список применённых правок — [`World::edits`].
    /// Объявить начало тика: потолок материализаций считается от сюда.
    pub fn begin_tick(&mut self) {
        // Retired pending-edit pages keep draining on quiet ticks with no
        // edits, at the same strict two-page budget as one edit operation.
        self.pending_cell_edits.trash.step(2);
        self.in_tick = true;
        self.materialized_in_tick = 0;
        self.applied_in_tick = 0;
        self.examined_in_tick = 0;
    }

    pub fn flush(&mut self) -> FlushStats {
        if !self.in_tick {
            // Live `BlastRange::step` drives ticks via `flush()` without
            // `begin_tick()`; advance `PageTrash` once per tick here too so
            // quiet ticks keep draining retired pages at the two-page budget.
            self.pending_cell_edits.trash.step(2);
            self.materialized_in_tick = 0;
            self.applied_in_tick = 0;
            self.examined_in_tick = 0;
        }
        self.applied.clear();
        self.taken.clear();
        self.completed.clear();
        let mut st = FlushStats::default();
        // Потолок материализаций — второй потолок дренажа, и он нужен
        // по той же причине, что первый: без него тик, в котором забой
        // вошёл в шестнадцать нетронутых чанков разом, стоит тридцать
        // четыре миллисекунды (ADR-114).
        //
        // Упёршаяся правка **откладывается, а не останавливает дренаж**.
        // Останавливать нельзя: очередь строго FIFO, и одна правка в
        // свежий чанк заперла бы за собой всё, что идёт в уже тронутые.
        // Замер: на потолке 8 это раздувало пик очереди с 3 388 до
        // 16 216 правок. Порядок при этом сохраняется там, где он значим:
        // правки в один воксель лежат в одном чанке и откладываются
        // вместе, а правки в разные воксели переставимы по построению.
        //
        // **Третий потолок — на просмотр.** Пустая правка не тратит
        // потолок правок и не должна: он считает затронутые воксели,
        // а она не трогает ни одного. Но найти это надо, и стоит это
        // поиска в дереве чанков. Без счёта просмотра дренаж крутился
        // бы, пока очередь не кончится, а длины у очереди нет
        // намеренно: приказ не имеет права молча потеряться.
        //
        // Замер (ADR-182): 200 000 пустых правок на мире 256×128×256
        // при потолке 4096 — **4.637 мс за один тик**, и ни один
        // потолок не сработал.
        //
        // Своего числа у потолка просмотра нет намеренно: тик
        // просматривает столько записей, сколько ему разрешено
        // применить правок.
        // Передачи между миром и телом — первыми и целиком (ADR-431).
        // Их держит потолок того, кто их ставит (тел за тик, клеток
        // в теле), а не потолок дренажа: отложенная передача оставляет
        // одну материю и в теле, и в мире. Свежий чанк им тоже не
        // помеха, но в счёт материализаций тика идёт.
        self.drain_transfers(&mut st);
        let mut deferred = std::mem::take(&mut self.defer_buf);
        deferred.clear();
        while self.applied_in_tick < self.max_edits_per_tick
            && deferred.len() < self.max_edits_per_tick
            && self.examined_in_tick < self.max_edits_per_tick
        {
            let Some(e) = self.queue.pop_front() else {
                break;
            };
            st.examined += 1;
            self.examined_in_tick += 1;
            let ci = self.chunk_index(e.x, e.y, e.z);
            let fresh_capped = self.chunks[ci].is_none()
                && self.materialized_in_tick >= self.max_materialize_per_tick;
            // Never let a pre-v41 legacy body source dig in an already-built
            // chunk jump ahead of an earlier deferred dig (e.g. a crushed
            // support stump waiting in a fresh chunk below a chunk boundary),
            // and stop scanning the queue once a legacy body source dig defers
            // so later edits in built chunks (including fills on the same cell)
            // cannot overtake it either.
            if fresh_capped || (e.by == LEGACY_BODY_SOURCE_BY && !deferred.is_empty()) {
                if fresh_capped {
                    st.materialize_capped = true;
                }
                deferred.push(e);
                if e.by == LEGACY_BODY_SOURCE_BY {
                    break;
                }
                continue;
            }
            self.forget_cell_edit(e, false);
            self.take(e, &mut st);
        }
        // Отложенное возвращается в голову очереди: в следующем тике
        // дренаж начнёт с него, иначе свежий чанк ждал бы вечно.
        for &e in deferred.iter().rev() {
            self.queue.push_front(e);
        }
        st.deferred = deferred.len();
        self.defer_buf = deferred;
        st.queued = self.queue.len();
        self.flush_epoch = self.flush_epoch.wrapping_add(1);
        if st.applied > 0 {
            self.mutation_epoch = self.mutation_epoch.wrapping_add(1);
        }
        st
    }

    /// Complete the body/world transfers produced after the main drain.
    /// Append to its deltas: accounting, navigation and publication still
    /// need every earlier edit. Producers bound transfers (ADR-431); normal
    /// edits keep their FIFO and the already consumed tick allowance.
    pub fn flush_transfers(&mut self) -> FlushStats {
        let mut st = FlushStats::default();
        self.drain_transfers(&mut st);
        st.queued = self.queue.len();
        self.flush_epoch = self.flush_epoch.wrapping_add(1);
        if st.applied > 0 {
            self.mutation_epoch = self.mutation_epoch.wrapping_add(1);
        }
        st
    }

    fn drain_transfers(&mut self, st: &mut FlushStats) {
        while let Some(e) = self.transfers.pop_front() {
            st.examined += 1;
            self.examined_in_tick += 1;
            self.forget_transfer_dig(e);
            self.forget_cell_edit(e, true);
            self.take(e, st);
        }
    }

    /// Применить одну правку дренажа и учесть её: в список завершённых,
    /// изъятого и применённого, в счёт тика.
    fn take(&mut self, mut e: Edit, st: &mut FlushStats) {
        self.forget_dig(e);
        if e.by == LEGACY_BODY_SOURCE_BY {
            self.forget_transfer_dig(e);
            e.by = NOBODY;
        }
        let fresh = self.chunks[self.chunk_index(e.x, e.y, e.z)].is_none();
        let previous = self.material(e.x, e.y, e.z);
        self.completed.push((e, previous));
        if e.expected_material()
            .is_some_and(|expected| expected != previous)
        {
            st.noop += 1;
            return;
        }
        // Nothing changed the voxel since `previous` was read.
        if let Some(was) = self.apply(e, previous) {
            if fresh {
                st.materialized += 1;
                self.materialized_in_tick += 1;
            }
            // Снятое — в список изъятого: экономика начислит его
            // заказчику, а бесхозное отправит в объявленный сток.
            if e.mat == AIR && was != AIR {
                self.taken.push((e.by, was));
            }
            self.applied.push(e);
            st.applied += 1;
            self.applied_in_tick += 1;
        } else {
            st.noop += 1;
        }
    }

    /// Применить одну правку. Возвращает материал, **который в вокселе
    /// был**, либо `None`, если правка ничего не изменила.
    ///
    /// Материал «до» возвращается, а не выбрасывается, потому что он
    /// нужен экономике: выкопанное начисляется по тому, что сняли,
    /// а не по тому, что осталось (`docs/07-economy.md`). Читается он
    /// здесь всё равно: `was` — материал вокселя сейчас.
    fn apply(&mut self, e: Edit, was: Mat) -> Option<Mat> {
        if was == e.mat {
            return None;
        }
        self.forget_floor_tile(e.x, e.z);
        let ci = self.chunk_index(e.x, e.y, e.z);
        self.materialize(ci);
        if let Some(c) = &mut self.chunks[ci] {
            Arc::make_mut(c).set(
                (e.x % CS as u32) as usize,
                (e.y % CS as u32) as usize,
                (e.z % CS as u32) as usize,
                e.mat,
            );
        }
        self.chunk_epoch[ci] = self.chunk_epoch[ci].wrapping_add(1);
        self.bits.set_bit(
            e.x,
            e.y,
            e.z,
            e.mat != AIR,
            self.wx as usize,
            self.nz as usize,
        );
        // The column's ceiling moves with the bit (ADR-313). Filling can
        // only raise it; emptying lowers it only when the cell taken was
        // the top one, and then the next cell down is found by a walk
        // that starts where the old ceiling was, not at the sky.
        let c = e.x as usize + self.nx as usize * e.z as usize;
        if e.mat != AIR {
            self.ceiling[c] = self.ceiling[c].max((e.y + 1) as u16);
        } else if u32::from(self.ceiling[c]) == e.y + 1 {
            let top = self.bits.column_top_below(
                e.x,
                e.z,
                e.y,
                self.wx as usize,
                self.nz as usize,
            );
            self.ceiling[c] = top as u16;
        }
        // Keeping the common sparse reset proportional to actual edits
        // costs one append here. A long battle falls back to the proven
        // full-chunk path instead of retaining an unbounded history.
        const RESET_LOG_LIMIT: usize = 65_536;
        if let Some(positions) = &mut self.reset_dirty {
            if positions.len() < RESET_LOG_LIMIT {
                positions.push([e.x, e.y, e.z]);
            } else {
                self.reset_dirty = None;
            }
        }
        Some(was)
    }

    /// Правки, применённые в последнем дренаже. Поток для рендера
    /// (ADR-103), вход связности и переворотов нав-клеток.
    pub fn edits(&self) -> &[Edit] {
        &self.applied
    }

    /// Collects deduplicated, chunk-index-sorted `Arc<Paletted>` handles for all
    /// materialized chunks touched by `edits` so an authoritative worker can hand
    /// pre-built chunks directly to a client read-replica without serial
    /// cold-chunk materialization on the UI thread (`N02`).
    pub fn collect_edited_chunks(&self, edits: &[Edit], out: &mut Vec<(usize, Arc<Paletted>)>) {
        out.clear();
        if edits.is_empty() {
            return;
        }
        let mut last_ci = usize::MAX;
        let mut seen = Vec::new();
        for &e in edits {
            if !self.inside(e.x, e.y, e.z) {
                continue;
            }
            let ci = self.chunk_index(e.x, e.y, e.z);
            if ci == last_ci {
                continue;
            }
            last_ci = ci;
            seen.push(ci);
        }
        seen.sort_unstable();
        seen.dedup();
        out.reserve(seen.len());
        for ci in seen {
            if let Some(chunk) = &self.chunks[ci] {
                out.push((ci, Arc::clone(chunk)));
            }
        }
    }

    /// Replays authoritative voxel edits onto a client read-replica without
    /// conditional requester filtering or pending-dig table allocations.
    pub fn apply_published_edits(&mut self, edits: &[Edit], queued: usize) {
        self.apply_published_edits_with_chunks(edits, &[], queued);
    }

    /// Replays authoritative voxel edits onto a client read-replica, installing
    /// pre-built authoritative `Arc<Paletted>` chunks directly (must be sorted
    /// strictly ascending by chunk index, as produced by [`Self::collect_edited_chunks`])
    /// to avoid serial procedural chunk materialization and palette writes on the UI thread.
    pub fn apply_published_edits_with_chunks(
        &mut self,
        edits: &[Edit],
        chunks: &[(usize, Arc<Paletted>)],
        queued: usize,
    ) {
        if !self.queue.is_empty() || !self.transfers.is_empty() {
            self.queue.clear();
            self.transfers.clear();
            self.pending_digs.clear();
            self.pending_transfer_digs.clear();
            self.pending_transfer_digs_count = 0;
            self.pending_cell_edits.reset_keeping_retired_pages();
        }
        self.applied.clear();
        self.taken.clear();
        self.completed.clear();
        if chunks.is_empty() {
            let mut mutated = false;
            for &e in edits {
                let was = self.material(e.x, e.y, e.z);
                if self.apply(e, was).is_some() {
                    mutated = true;
                }
                self.applied.push(e);
            }
            self.flush_epoch = self.flush_epoch.wrapping_add(1);
            if mutated {
                self.mutation_epoch = self.mutation_epoch.wrapping_add(1);
            }
            self.published_queued = Some(queued);
            return;
        }

        debug_assert!(
            chunks.windows(2).all(|w| w[0].0 < w[1].0),
            "published chunks must be strictly sorted by chunk index"
        );
        for (ci, chunk) in chunks {
            let ci = *ci;
            if ci < self.chunks.len() {
                if self.chunks[ci].is_none() {
                    self.touched_indices.insert(ci as u32);
                    self.materialized += 1;
                }
                self.chunks[ci] = Some(Arc::clone(chunk));
                self.chunk_epoch[ci] = self.chunk_epoch[ci].wrapping_add(1);
            }
        }

        let mut mutated = false;
        let mut last_ci = usize::MAX;
        let mut last_supplied = false;
        let mut last_tile = (u32::MAX, u32::MAX);
        self.applied.reserve(edits.len());
        const RESET_LOG_LIMIT: usize = 65_536;

        for &e in edits {
            if !self.inside(e.x, e.y, e.z) {
                self.applied.push(e);
                continue;
            }
            let ci = self.chunk_index(e.x, e.y, e.z);
            let supplied = if ci == last_ci {
                last_supplied
            } else {
                last_ci = ci;
                last_supplied = chunks.binary_search_by_key(&ci, |&(id, _)| id).is_ok();
                last_supplied
            };
            if supplied {
                mutated = true;
                let tile = (e.x >> 3, e.z >> 3);
                if tile != last_tile {
                    last_tile = tile;
                    self.forget_floor_tile(e.x, e.z);
                }
                let now_solid = e.mat != AIR;
                if self.bits.set_bit(
                    e.x,
                    e.y,
                    e.z,
                    now_solid,
                    self.wx as usize,
                    self.nz as usize,
                ) {
                    let c = e.x as usize + self.nx as usize * e.z as usize;
                    if now_solid {
                        self.ceiling[c] = self.ceiling[c].max((e.y + 1) as u16);
                    } else if u32::from(self.ceiling[c]) == e.y + 1 {
                        let top = self.bits.column_top_below(
                            e.x,
                            e.z,
                            e.y,
                            self.wx as usize,
                            self.nz as usize,
                        );
                        self.ceiling[c] = top as u16;
                    }
                }
                if let Some(positions) = &mut self.reset_dirty {
                    if positions.len() < RESET_LOG_LIMIT {
                        positions.push([e.x, e.y, e.z]);
                    } else {
                        self.reset_dirty = None;
                    }
                }
            } else {
                let was = self.material(e.x, e.y, e.z);
                if self.apply(e, was).is_some() {
                    mutated = true;
                }
            }
            self.applied.push(e);
        }
        self.flush_epoch = self.flush_epoch.wrapping_add(1);
        if mutated {
            self.mutation_epoch = self.mutation_epoch.wrapping_add(1);
        }
        self.published_queued = Some(queued);
    }

    #[inline]
    pub fn clear_published_state(&mut self) {
        self.published_queued = None;
    }

    /// Что снято последним дренажем: заказчик и материал, который
    /// в вокселе был. Вход экономики (`docs/07-economy.md`).
    pub fn completed(&self) -> &[(Edit, Mat)] {
        &self.completed
    }

    pub fn taken(&self) -> &[(u32, Mat)] {
        &self.taken
    }

    /// Explicit flat export, e.g. for the map cache. This materializes the
    /// entire logical volume on a paged reader. Use occupancy_word for lookups.
    pub fn bits(&self) -> &[u64] {
        self.bits.as_slice()
    }

    pub fn bit_words_per_row(&self) -> u32 {
        self.wx
    }

    /// Сколько чанков материализовано. Это и есть размер слоя изменений.
    pub fn touched_chunks(&self) -> usize {
        self.touched_indices.len()
    }

    /// Derived monotonic counter incremented whenever committed voxel contents change.
    #[inline]
    pub fn mutation_epoch(&self) -> u64 {
        self.mutation_epoch
    }

    /// Derived monotonic counter incremented on every `flush`, `flush_transfers`, reset, or `load`.
    #[inline]
    pub fn flush_epoch(&self) -> u64 {
        self.flush_epoch
    }

    /// Derived per-chunk monotonic counter incremented whenever committed voxel contents in `ci` change.
    #[inline]
    pub fn chunk_epoch(&self, ci: usize) -> u64 {
        self.chunk_epoch[ci]
    }

    /// Derived per-chunk monotonic counter incremented whenever `pending_digs` in `ci` change.
    #[inline]
    pub fn pending_dig_chunk_epoch(&self, ci: usize) -> u64 {
        self.pending_digs.epochs[ci]
    }

    /// Deterministic domain-local digest over committed `chunk_epoch` and queued `pending_digs`
    /// epochs for all `32³` chunks overlapping the half-open box `[lo, hi)`.
    /// Derived only; never saved or hashed in authoritative state.
    pub fn domain_state_digest(&self, lo: [i32; 3], hi: [i32; 3]) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x1000_0000_01b3);
        };
        mix(u64::from(self.nx));
        mix(u64::from(self.ny));
        mix(u64::from(self.nz));
        if self.nx == 0 || self.ny == 0 || self.nz == 0 {
            return h;
        }
        let dims = [self.nx as i32, self.ny as i32, self.nz as i32];
        let mut c0 = [0u32; 3];
        let mut c1 = [0u32; 3];
        let cs = CS as u32;
        for a in 0..3 {
            let start = lo[a].max(0);
            let end = hi[a].min(dims[a]);
            if start >= end {
                return h;
            }
            c0[a] = (start as u32) / cs;
            c1[a] = ((end - 1) as u32) / cs;
        }
        for cz in c0[2]..=c1[2] {
            for cy in c0[1]..=c1[1] {
                for cx in c0[0]..=c1[0] {
                    if let Some(ci) = self.chunk_of(cx * cs, cy * cs, cz * cs) {
                        mix(self.chunk_epoch[ci]);
                        mix(self.pending_digs.epochs[ci]);
                    }
                }
            }
        }
        h
    }

    /// Байты слоя изменений. Нетронутые чанки не стоят ничего.
    pub fn diff_bytes(&self) -> usize {
        self.touched_indices
            .iter()
            .filter_map(|&ci| self.chunks[ci as usize].as_ref())
            .map(|c| c.bytes())
            .sum()
    }

    /// Heap capacity in bytes, excluding per-allocation headers.
    pub fn bit_bytes(&self) -> usize {
        self.bits.bytes()
    }

    /// Heap capacity in bytes owned exclusively by this `World` instance
    /// (`Arc::strong_count == 1` on `Occupancy::Paged`), excluding COW pages
    /// shared with an authoritative world or another replica.
    pub fn private_bit_bytes(&self) -> usize {
        self.bits.private_bytes()
    }

    /// Записать **слой изменений** в буфер (ADR-229).
    ///
    /// Процедурный слой не пишется: он чистая функция от сида, и
    /// восстанавливается тем же генератором, которым был получен.
    /// Пишется только то, чего в генераторе нет, — тронутые чанки
    /// и очередь.
    ///
    /// Чанк пишется **номерами материалов**, повторами: номер
    /// и длина. Не внутренностями палитры — её порядок зависит
    /// от того, в каком порядке чанк заполняли, и не наблюдаем,
    /// а номер материала задаётся данными и обязан пережить
    /// перезагрузку пака (ADR-028).
    /// **Потолки не пишутся.** Они не состояние партии, а правила,
    /// по которым она идёт: приходят из `data/*.ron` и из кода
    /// вызывающего (ADR-140). Запиши их в файл — и правка `sim.ron`
    /// перестала бы действовать на загруженную партию, а в файле
    /// появился бы второй источник правды.
    pub fn save(&self, b: &mut fx::blob::Blob) {
        b.u32(self.nx);
        b.u32(self.ny);
        b.u32(self.nz);
        b.usize(self.materialized_in_tick);
        b.bool(self.in_tick);
        b.u64(self.materialized);
        // Тронутые чанки — по возрастанию номера. Порядок обхода
        // при записи фиксирован (`CLAUDE.md`), иначе один и тот же
        // мир давал бы разные файлы.
        b.u32(self.touched_indices.len() as u32);
        for &ci in &self.touched_indices {
            b.u32(ci);
            let c = self.chunks[ci as usize].as_ref().expect("тронутый чанк");
            c.save_rle(b);
        }
        let q: Vec<Edit> = self.queue.iter().copied().collect();
        save_edits(b, self.nx, self.nz, &q);
        save_edits(b, self.nx, self.nz, &self.applied);
    }

    /// Передачи между миром и телом, ещё не прошедшие дренаж (ADR-431).
    /// Отдельно от [`World::save`]: формат слоя изменений прежний,
    /// а очередь передач владелец снимка пишет в свой хвост.
    pub fn save_transfers(&self, b: &mut fx::blob::Blob) {
        let t: Vec<Edit> = self.transfers.iter().copied().collect();
        save_edits(b, self.nx, self.nz, &t);
    }

    pub fn load_transfers(&mut self, s: &mut fx::blob::Scan) -> bool {
        self.transfers = load_edits(s, self.nx, self.ny, self.nz)
            .into_iter()
            .collect();
        if self.transfers.iter().any(|e| e.by == LEGACY_BODY_SOURCE_BY) {
            self.transfers.clear();
            self.rebuild_pending_digs();
            return false;
        }
        self.rebuild_pending_digs();
        s.ok()
    }

    /// Прочитать слой изменений в **уже построенный из генератора**
    /// мир. Размеры обязаны совпасть: чужой мир — это не «немного
    /// другой», это другой файл.
    pub fn load(&mut self, s: &mut fx::blob::Scan) -> bool {
        if s.u32() != self.nx || s.u32() != self.ny || s.u32() != self.nz {
            return false;
        }
        self.materialized_in_tick = s.usize();
        self.in_tick = s.bool();
        self.materialized = s.u64();
        // The wire stores final chunk contents, not the edit history.
        self.reset_dirty = None;
        for slot in &mut self.probe_floor_tiles {
            let _ = slot.take();
        }
        let n = s.list(4);
        let mut touched_columns = Vec::with_capacity(n);
        for _ in 0..n {
            let ci = s.u32() as usize;
            if ci >= self.chunks.len() {
                return false;
            }
            let runs = s.list(4);
            let mut p = Paletted::new();
            let mut at = 0usize;
            for _ in 0..runs {
                let m = s.u16();
                let len = s.u16() as usize;
                if at + len > CS * CS * CS {
                    return false;
                }
                if m != AIR {
                    for k in at..at + len {
                        // Обратный ход обхода записи: y, z, x.
                        let (x, z, y) = (k % CS, (k / CS) % CS, k / (CS * CS));
                        p.set(x, y, z, m);
                    }
                }
                at += len;
            }
            if at != CS * CS * CS {
                return false;
            }
            p.widenings = 0;
            self.chunks[ci] = Some(Arc::new(p));
            self.touched_indices.insert(ci as u32);
            self.refresh_bits_of(ci);
            touched_columns.push(((ci as u32) % self.cx, (ci as u32) / (self.cx * self.cy)));
        }
        // The loaded chunk overrides generator occupancy. Rebuild only
        // horizontal chunk columns that changed, after all Y layers have
        // arrived; otherwise an earlier layer can hide a later one.
        touched_columns.sort_unstable();
        touched_columns.dedup();
        for (cx, cz) in touched_columns {
            for z in cz * CS as u32..((cz + 1) * CS as u32).min(self.nz) {
                for x in cx * CS as u32..((cx + 1) * CS as u32).min(self.nx) {
                    let top = self.bits.column_top_below(
                        x,
                        z,
                        self.ny,
                        self.wx as usize,
                        self.nz as usize,
                    );
                    self.forget_floor_tile(x, z);
                    self.ceiling[x as usize + self.nx as usize * z as usize] = top as u16;
                }
            }
        }
        self.queue = load_edits(s, self.nx, self.ny, self.nz)
            .into_iter()
            .collect();
        self.applied = load_edits(s, self.nx, self.ny, self.nz);
        // Снимок старше очереди передач её не несёт: пустая.
        self.transfers.clear();
        self.rebuild_pending_digs();
        self.mutation_epoch = self.mutation_epoch.wrapping_add(1);
        self.flush_epoch = self.flush_epoch.wrapping_add(1);
        for e in &mut self.chunk_epoch {
            *e = e.wrapping_add(1);
        }
        s.ok()
    }

    /// Перестроить битовый объём по чанку слоя изменений.
    ///
    /// Нужен ровно при загрузке: битовый объём построен генератором,
    /// а тронутый чанк генератор переопределяет. Правкой по одной
    /// здесь не обойтись — правок не сохраняли, сохраняли итог.
    fn refresh_bits_of(&mut self, ci: usize) {
        let cs = CS as u32;
        let a = (ci as u32) % self.cx;
        let bq = ((ci as u32) / self.cx) % self.cy;
        let c = (ci as u32) / (self.cx * self.cy);
        let (ox, oy, oz) = (a * cs, bq * cs, c * cs);
        let width = self.nx.saturating_sub(ox).min(cs);
        if width == 0 {
            return;
        }
        let shift = ox & 63;
        let mask = ((1u64 << width) - 1) << shift;
        let xw = (ox >> 6) as usize;
        let y_end = self.ny.saturating_sub(oy).min(cs);
        let z_end = self.nz.saturating_sub(oz).min(cs);
        let chunk = self.chunks[ci]
            .as_ref()
            .expect("чанк только что поставлен")
            .clone();
        for ly in 0..y_end {
            for lz in 0..z_end {
                let mut row_bits = 0u32;
                for lx in 0..width {
                    if chunk.get(lx as usize, ly as usize, lz as usize) != AIR {
                        row_bits |= 1u32 << lx;
                    }
                }
                self.bits.update_word_masked(
                    xw,
                    (oy + ly) as usize,
                    (oz + lz) as usize,
                    mask,
                    u64::from(row_bits) << shift,
                    self.wx as usize,
                    self.nz as usize,
                );
            }
        }
    }
}

/// Список правок — **отрезками по линейному номеру воксела**.
///
/// Замер (ADR-229): очередь эталонного сценария на трёхсотом тике
/// весит 48 МБ из пятидесяти, если писать каждую правку четырьмя
/// полями. Причина не в формате, а в самой очереди: копатель ставит
/// в неё шар вокселей, а потолок дренажа меньше, и хвост растёт
/// каждый тик.
///
/// Шар обходится по `x` внутри, значит подряд идущие правки —
/// это подряд идущие номера с одним материалом и одним заказчиком.
/// Отрезок пишется разностью от конца прошлого (зигзаг), материалом,
/// заказчиком и длиной, всё переменной длиной.
///
/// **Заказчик входит в отрезок, а не теряется** (ADR-230): выкопанное
/// начисляется тому, кто копал, и правка без заказчика ушла бы в сток.
/// Отрезки от этого не мельчают: шар копателя заказан целиком одним.
///
/// **Порядок сохраняется точно.** Очередь FIFO, и отрезок — это
/// запись о подряд идущих её элементах, а не их пересортировка.
pub fn save_edits(b: &mut fx::blob::Blob, nx: u32, nz: u32, e: &[Edit]) {
    let at = |x: u32, y: u32, z: u32| (y as u64 * nz as u64 + z as u64) * nx as u64 + x as u64;
    b.u32(e.len() as u32);
    let mut runs: Vec<(u64, Mat, u32, u32)> = Vec::new();
    for x in e {
        let i = at(x.x, x.y, x.z);
        match runs.last_mut() {
            Some((s, m, n, by)) if *m == x.mat && *by == x.by && *s + u64::from(*n) == i => *n += 1,
            _ => runs.push((i, x.mat, 1, x.by)),
        }
    }
    b.u32(runs.len() as u32);
    let mut prev = 0i64;
    for &(i, m, n, by) in &runs {
        b.ivar(i as i64 - prev);
        b.uvar(u64::from(m));
        b.uvar(u64::from(n));
        b.uvar(u64::from(by));
        prev = i as i64 + i64::from(n);
    }
}

pub fn load_edits(s: &mut fx::blob::Scan, nx: u32, ny: u32, nz: u32) -> Vec<Edit> {
    let total = s.u32() as usize;
    // A cell past the top of the world would index past the occupancy
    // volume when the edit is applied (ADR-464).
    let cells = u64::from(nx) * u64::from(ny) * u64::from(nz);
    let nruns = s.list(4);
    let mut out = Vec::with_capacity(total.min(1 << 24));
    let mut prev = 0i64;
    for _ in 0..nruns {
        let start = prev + s.ivar();
        let m = s.uvar() as Mat;
        let n = s.uvar();
        let by = s.uvar() as u32;
        // Бессмыслица **по смыслу**, а не по длине: отрицательное
        // начало отрезка или отрезок длиннее всего списка. Молча
        // вернуть пустоту нельзя — обрезанный файл прочитался бы
        // как пустая очередь, то есть как другая партия.
        if start < 0
            || n > total as u64
            || out.len() as u64 + n > total as u64
            || start as u64 + n > cells
        {
            s.spoil();
            return Vec::new();
        }
        for k in 0..n {
            let i = start as u64 + k;
            let x = (i % nx as u64) as u32;
            let z = ((i / nx as u64) % nz as u64) as u32;
            let y = (i / (nx as u64 * nz as u64)) as u32;
            out.push(Edit {
                x,
                y,
                z,
                mat: m,
                by,
            });
        }
        prev = start + n as i64;
    }
    if out.len() != total {
        s.spoil();
        return Vec::new();
    }
    out
}

#[cfg(test)]
mod codec_tests {
    use super::*;
    use fx::blob::{Blob, Scan};
    use fx::rng::Rng;

    /// **Правка выше мира — испорченный файл** (ADR-464): воксель за
    /// верхом объёма при применении правки читался бы мимо битового
    /// объёма, то есть паникой, а не ошибкой чтения.
    #[test]
    fn an_edit_above_the_world_is_refused() {
        let mut b = Blob::new();
        let above = Edit {
            x: 3,
            y: 64,
            z: 5,
            mat: 2,
            by: 0,
        };
        save_edits(&mut b, 64, 64, &[above]);
        let mut s = Scan::new(&b.v);
        assert!(load_edits(&mut s, 64, 64, 64).is_empty());
        assert!(!s.ok());
        let mut s = Scan::new(&b.v);
        assert_eq!(load_edits(&mut s, 64, 65, 64), vec![above]);
        assert!(s.ok());
    }

    /// **Сжатие отрезками не имеет права менять ни состав, ни порядок.**
    ///
    /// Очередь правок — FIFO, и её порядок задаёт, что окажется в мире
    /// при столкновении двух правок в один воксель. Перестановка
    /// молча изменила бы исход, а счётчик длины остался бы верным —
    /// ровно та ловушка, из-за которой в этом файле проверяют мир,
    /// а не число применённых правок.
    #[test]
    fn packing_edits_keeps_both_order_and_content() {
        let (nx, ny, nz) = (256u32, 128u32, 256u32);
        let mut r = Rng::new(9, 0x3D1);
        for case in 0..8u64 {
            let mut want: Vec<Edit> = Vec::new();
            // Смесь трёх видов: шар копателя (подряд идущие номера
            // от одного заказчика), одиночные правки вразброс
            // от разных и повтор одного воксела разным материалом —
            // сжатие обязано пережить все три.
            for who in 0..4u32 {
                let (cx, cy, cz) = (
                    r.range(12, nx as i32 - 12),
                    r.range(12, ny as i32 - 12),
                    r.range(12, nz as i32 - 12),
                );
                for dy in -3..=3i32 {
                    for dz in -3..=3i32 {
                        for dx in -3..=3i32 {
                            want.push(Edit {
                                x: (cx + dx) as u32,
                                y: (cy + dy) as u32,
                                z: (cz + dz) as u32,
                                mat: AIR,
                                by: who,
                            });
                        }
                    }
                }
            }
            for _ in 0..200 {
                want.push(Edit {
                    x: r.below(nx),
                    y: r.below(ny),
                    z: r.below(nz),
                    mat: (r.below(5) + case as u32) as Mat,
                    by: r.below(7),
                });
            }
            // Тот же воксель, тот же материал, разные заказчики:
            // заказчик обязан разрывать отрезок, иначе выкопанное
            // после загрузки пошло бы не тому (ADR-230).
            for m in 0..6u16 {
                want.push(Edit {
                    x: 7,
                    y: 7,
                    z: 7,
                    mat: m,
                    by: m as u32,
                });
            }
            for who in 0..4u32 {
                want.push(Edit {
                    x: 9,
                    y: 9,
                    z: 9,
                    mat: AIR,
                    by: who,
                });
            }
            let mut b = Blob::new();
            save_edits(&mut b, nx, nz, &want);
            let mut s = Scan::new(&b.v);
            let got = load_edits(&mut s, nx, ny, nz);
            assert!(s.ok());
            assert_eq!(got, want, "случай {case}");
        }
    }

    /// Пустой список — это список, а не отсутствие поля.
    #[test]
    fn an_empty_edit_list_round_trips() {
        let mut b = Blob::new();
        save_edits(&mut b, 64, 64, &[]);
        let mut s = Scan::new(&b.v);
        assert!(load_edits(&mut s, 64, 64, 64).is_empty());
        assert!(s.ok());
    }

    /// **Обрезанный список правок — порча, а не пустая очередь.**
    ///
    /// Разница существенная: пустая очередь это законное состояние,
    /// и вернув её молча, читатель отдал бы другую партию вместо
    /// отказа.
    #[test]
    fn a_truncated_edit_list_is_spoiled_not_empty() {
        let want: Vec<Edit> = (0..50)
            .map(|k| Edit {
                x: k,
                y: 3,
                z: 5,
                mat: 2,
                by: k % 3,
            })
            .collect();
        let mut b = Blob::new();
        save_edits(&mut b, 64, 64, &want);
        for cut in 0..b.v.len() {
            let mut s = Scan::new(&b.v[..cut]);
            let got = load_edits(&mut s, 64, 64, 64);
            assert!(
                !s.ok() || got == want,
                "обрезка на {cut} байте дала {} правок и не пожаловалась",
                got.len()
            );
        }
    }

    /// Шар копателя обязан лечь **отрезками**, а не по правке на запись.
    /// Замер, ради которого сжатие и появилось: очередь эталонного
    /// сценария весила 48 МБ из пятидесяти.
    #[test]
    fn a_diggers_ball_packs_into_runs() {
        let (nx, nz) = (256u32, 256u32);
        let mut ball = Vec::new();
        for dy in -10..=10i32 {
            for dz in -10..=10i32 {
                for dx in -10..=10i32 {
                    if dx * dx + dy * dy + dz * dz > 100 {
                        continue;
                    }
                    ball.push(Edit {
                        x: (60 + dx) as u32,
                        y: (60 + dy) as u32,
                        z: (60 + dz) as u32,
                        mat: AIR,
                        by: 17,
                    });
                }
            }
        }
        let mut b = Blob::new();
        save_edits(&mut b, nx, nz, &ball);
        // Четырнадцать байт на правку — то, с чего начинали.
        assert!(
            b.len() * 6 < ball.len() * 14,
            "шар из {} правок лёг в {} байт — сжатия нет",
            ball.len(),
            b.len()
        );
    }
}

#[cfg(test)]
mod tests {

    /// **Потолки меняют «когда», но никогда «что».**
    ///
    /// Точечные тесты выше проверяют по случаю. Этот гоняет случайные
    /// партии правок через **все** сочетания потолков и требует, чтобы
    /// мир в конце был тот же, что без потолков вовсе.
    ///
    /// Проверять надо конечный мир, а не число применённых правок:
    /// правка, применённая дважды, и правка, потерянная вместе с парной
    /// ей, дают верный счётчик и разный мир.
    ///
    /// Партия устроена так, чтобы ловить **и потерю, и перестановку**,
    /// а это разные требования и они тянут в разные стороны. Перестановка
    /// видна только когда в один воксель бьют не раз и разным материалом;
    /// откладывание случается только когда свежих чанков много. Поэтому
    /// чанков тридцать два, а мест внутри чанка — четыре: попаданий
    /// в один воксель много, и свежих чанков тоже.
    ///
    /// Случайность своя, из `fx::rng`: внешний генератор свойств — это
    /// зависимость, а сид здесь обязан быть явным (`CLAUDE.md`).
    #[test]
    fn caps_change_when_not_what() {
        struct Layers;
        impl Generator for Layers {
            fn material(&self, x: u32, y: u32, z: u32) -> Mat {
                if y > 20 {
                    return AIR;
                }
                (1 + ((x / 7) ^ (y / 3) ^ (z / 5)) % 3) as Mat
            }
        }
        // 8×1×4 = 32 чанка по 32³.
        let dims = (256u32, 32u32, 128u32);
        let chunks = (dims.0 / 32) * (dims.1 / 32) * (dims.2 / 32);

        let plan = |seed: u64| -> Vec<Edit> {
            let mut r = fx::rng::Rng::new(seed, 0xE417);
            (0..500)
                .map(|_| {
                    let c = r.below(chunks);
                    let (cx, cz) = (c % (dims.0 / 32), c / (dims.0 / 32));
                    // Четыре места в чанке — чтобы в один воксель
                    // попадали многократно.
                    let slot = r.below(4);
                    let (ox, oy, oz) = (5 + (slot & 1) * 9, 5 + (slot >> 1) * 7, 6);
                    Edit::put(cx * 32 + ox, oy, cz * 32 + oz, r.below(4) as Mat)
                })
                .collect()
        };

        let run = |edits: &[Edit], max_edits: usize, max_mat: usize| -> u64 {
            let mut w = World::new(dims.0, dims.1, dims.2, 4096, Box::new(Layers));
            w.max_edits_per_tick = max_edits;
            w.max_materialize_per_tick = max_mat;
            for &e in edits {
                w.queue_edit(e);
            }
            let mut guard = 0;
            while w.queued() > 0 {
                w.begin_tick();
                w.flush();
                guard += 1;
                assert!(
                    guard < 10_000,
                    "очередь не сходится: {} осталось",
                    w.queued()
                );
            }
            // Хеш мира целиком: только он доказывает совпадение, и он же
            // дешевле снимка. Сложение заворачиванием — ассоциативно.
            let mut h = 0u64;
            for z in 0..dims.2 {
                for y in 0..dims.1 {
                    for x in 0..dims.0 {
                        let v = w.material(x, y, z) as u64;
                        h = h.wrapping_mul(0x100_0000_01b3)
                            ^ v.wrapping_add((x as u64) << 20)
                            ^ ((y as u64) << 10)
                            ^ (z as u64);
                    }
                }
            }
            h
        };

        for seed in 0..6u64 {
            let edits = plan(seed);
            let want = run(&edits, usize::MAX, usize::MAX);
            for &(me, mm) in &[(1usize, 1usize), (3, 1), (1, 4), (7, 2), (64, 3), (500, 32)] {
                assert_eq!(
                    run(&edits, me, mm),
                    want,
                    "сид {seed}, потолки правок {me} и материализаций {mm}: \\
мир разошёлся с беспотолочным"
                );
            }
        }
    }

    /// Потолок материализаций обязан **откладывать** правку, а не
    /// съедать её: иначе дыра в мире просто не появится, и никто
    /// об этом не узнает.
    #[test]
    fn materialize_cap_defers_edits_instead_of_losing_them() {
        struct Solid;
        impl Generator for Solid {
            fn material(&self, _x: u32, _y: u32, _z: u32) -> Mat {
                7
            }
        }
        // Мир из 4×1×1 чанков; правки идут по одной в каждый.
        let mut w = World::new(128, 32, 32, 1000, Box::new(Solid));
        w.max_materialize_per_tick = 1;
        for c in 0..4u32 {
            w.queue_dig(c * 32 + 5, 5, 5);
        }

        let st = w.flush();
        assert_eq!(st.applied, 1, "за тик — один свежий чанк");
        assert_eq!(st.materialized, 1);
        assert!(st.materialize_capped);
        assert_eq!(st.deferred, 3);
        assert_eq!(st.queued, 3, "остальные ждут, а не пропали");

        // Четыре тика — четыре дырки, ни одной потерянной.
        for _ in 0..3 {
            w.flush();
        }
        for c in 0..4u32 {
            assert_eq!(w.material(c * 32 + 5, 5, 5), AIR, "чанк {c}");
        }
        assert_eq!(w.queued(), 0);
    }

    /// **Потолок правок считается за тик, а не за дренаж** (ADR-132,
    /// ADR-431). Дренажей в тике три; потолок внутри одного вызова
    /// пропускал втрое больше объявленного. Вне тика дренаж по-прежнему
    /// считает с нуля.
    #[test]
    fn the_edit_ceiling_holds_across_the_drains_of_a_tick() {
        let mut w = World::new(64, 32, 64, 1000, Box::new(Layers { h: 30 }));
        w.max_edits_per_tick = 50;
        for x in 1..63 {
            for z in 1..4 {
                w.queue_dig(x, 20, z);
            }
        }
        w.begin_tick();
        let applied: usize = (0..3).map(|_| w.flush().applied).sum();
        assert_eq!(applied, 50, "three drains of one tick applied {applied}");
        w.begin_tick();
        assert_eq!(w.flush().applied, 50, "the next tick starts afresh");
        // A world never driven by ticks: every drain counts on its own.
        let mut untimed = World::new(64, 32, 64, 1000, Box::new(Layers { h: 30 }));
        untimed.max_edits_per_tick = 50;
        for x in 1..63 {
            for z in 1..4 {
                untimed.queue_dig(x, 20, z);
            }
        }
        let applied: usize = (0..2).map(|_| untimed.flush().applied).sum();
        assert_eq!(applied, 100);
    }

    /// **Передачи между миром и телом идут первыми и целиком**
    /// (ADR-431): ни потолок правок, ни хвост приказов перед ними их не
    /// задерживают, и порядок между ними — порядок постановки. Очередь
    /// передач живёт в снимке своего владельца.
    #[test]
    fn transfers_drain_first_and_whole_behind_a_backlog() {
        let mut w = World::new(64, 32, 64, 1000, Box::new(Layers { h: 30 }));
        w.max_edits_per_tick = 10;
        for x in 1..63 {
            w.queue_dig(x, 20, 1);
        }
        for x in 1..31 {
            w.queue_transfer(Edit::dig(x, 25, 5));
        }
        w.queue_transfer(Edit::put(5, 25, 5, 7));
        let mut saved = fx::blob::Blob::new();
        w.save_transfers(&mut saved);
        w.begin_tick();
        let st = w.flush();
        assert_eq!(w.material(5, 25, 5), 7, "the later transfer ran first");
        assert!((1..31)
            .filter(|&x| x != 5)
            .all(|x| w.material(x, 25, 5) == AIR));
        assert_eq!(
            st.applied, 31,
            "transfers wait for nobody, orders for the ceiling"
        );
        assert!(w.solid(1, 20, 1), "an order got past the spent ceiling");
        let mut back = World::new(64, 32, 64, 1000, Box::new(Layers { h: 30 }));
        assert!(back.load_transfers(&mut fx::blob::Scan::new(&saved.v)));
        assert_eq!(back.queued(), 31);
        back.flush();
        assert_eq!(back.material(5, 25, 5), 7);
    }

    #[test]
    fn pending_digs_follow_duplicate_deferred_and_restored_queues() {
        let make = || World::new(64, 32, 64, 1000, Box::new(Layers { h: 30 }));
        let mut w = make();
        let p = [5, 10, 5];
        w.queue_edit(Edit::dig_if(p[0], p[1], p[2], 1));
        w.queue_edit(Edit::dig_if(p[0], p[1], p[2], 1));
        w.queue_transfer(Edit::dig(p[0], p[1], p[2]));
        w.queue_edit(Edit::put(6, 10, 5, 2));
        w.queue_dig(0, 10, 5);
        assert!(w.has_pending_dig(p[0], p[1], p[2]));
        assert!(!w.has_pending_dig(6, 10, 5));
        assert!(!w.has_pending_dig(0, 10, 5));

        let (mut saved, mut transfers) = (fx::blob::Blob::new(), fx::blob::Blob::new());
        w.save(&mut saved);
        w.save_transfers(&mut transfers);
        let mut back = make();
        assert!(back.load(&mut fx::blob::Scan::new(&saved.v)));
        assert!(back.load_transfers(&mut fx::blob::Scan::new(&transfers.v)));
        let mut same = fx::blob::Blob::new();
        back.save(&mut same);
        assert_eq!(
            same.v, saved.v,
            "the derived index changes no snapshot bytes"
        );
        for world in [&mut w, &mut back] {
            world.max_edits_per_tick = 1;
            world.begin_tick();
            world.flush(); // the transfer uses the applied allowance
            assert!(world.has_pending_dig(p[0], p[1], p[2]));
            world.begin_tick();
            world.flush(); // first duplicate is a no-op; one still waits
            assert!(world.has_pending_dig(p[0], p[1], p[2]));
            world.begin_tick();
            world.flush();
            assert!(!world.has_pending_dig(p[0], p[1], p[2]));
        }
        let mut deferred = make();
        deferred.max_materialize_per_tick = 0;
        deferred.queue_dig(8, 10, 8);
        assert!(deferred.flush().materialize_capped);
        assert!(deferred.has_pending_dig(8, 10, 8));
        deferred.max_materialize_per_tick = 4;
        deferred.flush();
        assert!(!deferred.has_pending_dig(8, 10, 8));
        deferred.queue_dig(9, 10, 9);
        deferred.reset_generator_regions(Box::new(Layers { h: 30 }), &[]);
        assert!(!deferred.has_pending_dig(9, 10, 9));
    }

    #[test]
    fn late_transfers_append_deltas_without_reopening_the_regular_allowance() {
        let mut w = World::new(64, 32, 64, 1, Box::new(Layers { h: 30 }));
        w.begin_tick();
        w.queue_dig(5, 10, 5);
        assert_eq!(w.flush().applied, 1);
        let first = w.completed()[0];
        w.queue_transfer(Edit::dig(6, 10, 5));
        w.queue_dig(7, 10, 5);
        assert_eq!(w.flush_transfers().applied, 1);
        assert_eq!(w.completed().len(), 2);
        assert_eq!(w.completed()[0], first);
        assert_eq!(w.edits().len(), 2);
        assert_eq!(w.taken().len(), 2);
        assert_eq!(w.transfers_queued(), 0);
        assert!(!w.has_pending_dig(6, 10, 5));
        assert!(w.has_pending_dig(7, 10, 5));
        assert_eq!(w.flush().applied, 0, "normal edits still have no allowance");
        assert!(w.solid(7, 10, 5));
        w.begin_tick();
        assert_eq!(w.flush().applied, 1);
    }

    /// Правки в уже материализованный чанк потолок не трогает: он
    /// ограничивает построение из генератора, а не работу вообще.
    #[test]
    fn materialize_cap_does_not_throttle_touched_chunks() {
        struct Solid;
        impl Generator for Solid {
            fn material(&self, _x: u32, _y: u32, _z: u32) -> Mat {
                7
            }
        }
        let mut w = World::new(64, 32, 32, 1000, Box::new(Solid));
        w.max_materialize_per_tick = 1;
        w.queue_dig(5, 5, 5);
        w.flush();

        for y in 6..30 {
            w.queue_dig(5, y, 5);
        }
        let st = w.flush();
        assert_eq!(st.applied, 24);
        assert_eq!(st.materialized, 0);
        assert!(!st.materialize_capped);
    }

    /// Колоночный вход генератора и повоксельный обязаны давать один
    /// и тот же чанк. Разойдутся — разойдётся весь мир, молча.
    #[test]
    fn column_and_per_voxel_generators_build_the_same_chunk() {
        struct Ridged;
        impl Generator for Ridged {
            fn material(&self, x: u32, y: u32, z: u32) -> Mat {
                if y < 4 + (x * 7 + z * 13) % 19 {
                    ((x ^ y ^ z) % 5 + 1) as Mat
                } else {
                    AIR
                }
            }
            // Переопределения нет: работает запасной повоксельный путь.
        }
        struct Fast;
        impl Generator for Fast {
            fn material(&self, x: u32, y: u32, z: u32) -> Mat {
                Ridged.material(x, y, z)
            }
            fn column(&self, x: u32, z: u32, y0: u32, out: &mut [Mat]) {
                let h = 4 + (x * 7 + z * 13) % 19;
                for (i, o) in out.iter_mut().enumerate() {
                    let y = y0 + i as u32;
                    *o = if y < h {
                        ((x ^ y ^ z) % 5 + 1) as Mat
                    } else {
                        AIR
                    };
                }
            }
        }

        let mut a = World::new(64, 64, 64, 1, Box::new(Ridged));
        let mut b = World::new(64, 64, 64, 1, Box::new(Fast));
        a.queue_dig(1, 1, 1);
        b.queue_dig(1, 1, 1);
        a.flush();
        b.flush();
        for z in 0..32 {
            for y in 0..32 {
                for x in 0..32 {
                    assert_eq!(a.material(x, y, z), b.material(x, y, z), "{x} {y} {z}");
                }
            }
        }
    }
    use super::*;

    /// Слоистый генератор: низ твёрдый, верх воздух, плюс «жила»
    /// в середине — чтобы материал был не один.
    struct Layers {
        h: u32,
    }
    impl Generator for Layers {
        fn material(&self, x: u32, y: u32, z: u32) -> Mat {
            if y >= self.h {
                AIR
            } else if (x / 4 + z / 4).is_multiple_of(5) && y > self.h / 2 {
                7
            } else {
                2
            }
        }
    }

    fn world() -> World {
        World::new(64, 48, 64, 1000, Box::new(Layers { h: 30 }))
    }

    #[test]
    fn pristine_reset_restores_only_edited_layers_and_exact_tops() {
        let mut w = World::new(64, 96, 64, 1000, Box::new(Layers { h: 70 }));
        for (x, y, z, mat) in [
            (5, 12, 5, AIR),
            (6, 40, 5, AIR),
            (7, 69, 5, AIR),
            (8, 84, 5, 3),
        ] {
            w.queue_edit(Edit {
                x,
                y,
                z,
                mat,
                by: NOBODY,
            });
        }
        while w.queued() != 0 {
            w.flush();
        }
        assert_eq!(w.column_ceiling(8, 5), 85);
        assert_eq!(w.touched_chunks(), 3);
        w.restore_pristine();
        let fresh = World::new(64, 96, 64, 1000, Box::new(Layers { h: 70 }));
        assert_eq!(w.bits(), fresh.bits());
        assert_eq!(w.touched_chunks(), 0);
        for z in 0..64 {
            for x in 0..64 {
                assert_eq!(w.column_ceiling(x, z), fresh.column_ceiling(x, z));
            }
        }
        for (x, y, z) in [(5, 12, 5), (6, 40, 5), (7, 69, 5), (8, 84, 5)] {
            assert_eq!(w.material(x, y, z), fresh.material(x, y, z));
        }
    }

    /// Потолок колонки обязан отвечать ровно то, что ответил бы обход
    /// от неба (ADR-313) — и после правок тоже. Правка вверх поднимает
    /// потолок, снятие с самого верха опускает его на следующий занятый
    /// воксель, а снятие изнутри толщи не трогает вовсе.
    #[test]
    fn the_column_ceiling_answers_as_a_walk_from_the_sky_would() {
        let walk = |w: &World, x: u32, z: u32| {
            (0..w.ny)
                .rev()
                .find(|&y| w.solid(x, y, z))
                .map_or(0, |y| y + 1)
        };
        let check = |w: &World, when: &str| {
            for z in 0..w.nz {
                for x in 0..w.nx {
                    assert_eq!(
                        w.column_ceiling(x, z),
                        walk(w, x, z),
                        "колонка {x},{z} {when}"
                    );
                }
            }
        };
        let mut w = world();
        check(&w, "у свежего мира");
        assert_eq!(w.column_ceiling(5, 5), 30, "слоистый генератор до 30");
        assert_eq!(w.column_ceiling(64, 0), 0, "за миром потолка нет");
        // Строится вверх: потолок обязан подняться.
        w.queue_edit(Edit {
            x: 5,
            y: 40,
            z: 5,
            mat: 2,
            by: NOBODY,
        });
        w.flush();
        assert_eq!(w.column_ceiling(5, 5), 41);
        check(&w, "после постройки");
        // Снимается верх: потолок обязан опуститься до толщи под ним.
        w.queue_dig(5, 40, 5);
        w.flush();
        assert_eq!(w.column_ceiling(5, 5), 30);
        // Снимается изнутри толщи: потолок стоит.
        w.queue_dig(5, 10, 5);
        w.flush();
        assert_eq!(w.column_ceiling(5, 5), 30);
        // Снимается верхний воксель толщи, один за другим.
        for y in (20..30).rev() {
            w.queue_dig(5, y, 5);
            w.flush();
            assert_eq!(w.column_ceiling(5, 5), y, "сняли {y}");
        }
        check(&w, "после копки");
        // Колонка выбирается до дна-рамки: у рамки потолок единица.
        for y in (1..20).rev() {
            w.queue_dig(5, y, 5);
        }
        w.flush();
        check(&w, "после выборки до рамки");
    }

    #[test]
    fn snapshot_restores_ceiling_after_raising_and_digging_columns() {
        let mut original = world();
        original.queue_edit(Edit::put(5, 40, 5, 3));
        original.queue_dig(6, 29, 5);
        original.queue_dig(6, 28, 5);
        original.queue_edit(Edit::put(38, 43, 38, 3));
        original.flush();
        let mut bytes = fx::blob::Blob::new();
        original.save(&mut bytes);
        let mut restored = world();
        assert!(restored.load(&mut fx::blob::Scan::new(&bytes.v)));
        for z in 0..original.nz {
            for x in 0..original.nx {
                assert_eq!(
                    original.column_ceiling(x, z),
                    restored.column_ceiling(x, z),
                    "column {x},{z}"
                );
            }
        }
    }

    /// Нетронутый мир обязан совпадать с генератором во всех вокселях —
    /// и по материалу, и по битовому объёму. Расхождение здесь означает,
    /// что навигация и рендер смотрят в разные миры.
    #[test]
    fn untouched_world_matches_the_generator() {
        let w = world();
        let g = Layers { h: 30 };
        for z in 0..w.nz {
            for y in 0..w.ny {
                for x in 0..w.nx {
                    let m = g.material(x, y, z);
                    assert_eq!(w.material(x, y, z), m, "материал ({x},{y},{z})");
                    assert_eq!(w.solid(x, y, z), m != AIR, "бит ({x},{y},{z})");
                }
            }
        }
        assert_eq!(
            w.touched_chunks(),
            0,
            "нетронутый мир не должен ничего хранить"
        );
    }

    /// Правка видна **в тот же дренаж** и в материале, и в битах
    /// (`CLAUDE.md`, «мир меняется для симуляции в тот же тик»).
    #[test]
    fn edit_is_visible_immediately_in_both_layers() {
        let mut w = world();
        assert!(w.solid(10, 5, 10));
        w.queue_dig(10, 5, 10);
        let st = w.flush();
        assert_eq!(st.applied, 1);
        assert_eq!(w.material(10, 5, 10), AIR);
        assert!(!w.solid(10, 5, 10));
        assert_eq!(w.edits(), &[Edit::dig(10, 5, 10)]);
        assert_eq!(w.touched_chunks(), 1, "тронут ровно один чанк");
    }

    /// Потолок соблюдается точно, а остаток остаётся в очереди —
    /// не теряется. Потолок защищает тик; потеря приказа сломала бы
    /// экономику.
    #[test]
    fn cap_is_exact_and_the_rest_stays_queued() {
        let mut w = World::new(64, 48, 64, 100, Box::new(Layers { h: 30 }));
        // От единицы: столбец `x = 0` и ряд `z = 0` — рамка мира,
        // и правка в них в очередь не попадает (ADR-034).
        for i in 0..250u32 {
            w.queue_dig(1 + i % 60, 5, 1 + i / 60);
        }
        let st = w.flush();
        assert_eq!(st.applied, 100);
        assert_eq!(st.queued, 150);
        assert_eq!(w.edits().len(), 100);
        let st = w.flush();
        assert_eq!(st.applied, 100);
        assert_eq!(st.queued, 50);
        let st = w.flush();
        assert_eq!(st.applied, 50);
        assert_eq!(st.queued, 0);
    }

    /// Пустая правка не тратит потолок **правок**: снять уже снятое —
    /// не работа, а потолок считает затронутые воксели (ADR-045).
    /// Потолок **просмотра** она тратит — см.
    /// `empty_edits_cannot_eat_the_tick`.
    #[test]
    fn noop_edits_do_not_spend_the_cap() {
        let mut w = World::new(64, 48, 64, 10, Box::new(Layers { h: 30 }));
        for _ in 0..8 {
            w.queue_dig(10, 5, 10);
        }
        w.queue_dig(11, 5, 10);
        w.queue_dig(12, 5, 10);
        let st = w.flush();
        assert_eq!(st.applied, 3, "три разных воксела");
        assert_eq!(st.noop, 7);
        assert_eq!(st.queued, 0);
    }

    /// **Пустые правки не могут съесть тик.**
    ///
    /// Потолок правок они не тратят и не должны — это канон. Но очередь
    /// у мира не ограничена по длине намеренно: приказ не имеет права
    /// молча потеряться. Значит, без потолка просмотра миллион копок
    /// по уже выкопанному съедал весь тик, не нарушив ни одного
    /// правила, — ровно тот отказ в обслуживании, от которого очередь
    /// и защищает (`CLAUDE.md`, ADR-182).
    #[test]
    fn empty_edits_cannot_eat_the_tick() {
        const CAP: usize = 64;
        let mut w = World::new(64, 48, 64, CAP, Box::new(Layers { h: 30 }));
        // Сперва выкопать по-настоящему, дальше копать то же место.
        w.queue_dig(10, 5, 10);
        assert_eq!(w.flush().applied, 1);
        for _ in 0..10_000 {
            w.queue_dig(10, 5, 10);
        }
        let st = w.flush();
        assert_eq!(st.applied, 0, "копать там уже нечего");
        assert_eq!(st.examined, CAP, "просмотр очереди ничем не ограничен");
        assert_eq!(st.noop, CAP);
        assert_eq!(
            st.queued,
            10_000 - CAP,
            "остаток обязан ждать в очереди, а не пропасть"
        );
    }

    /// Дренаж строго FIFO: порядок применения не зависит ни от чего,
    /// кроме порядка постановки.
    #[test]
    fn drain_order_is_fifo() {
        let mut w = World::new(64, 48, 64, 3, Box::new(Layers { h: 30 }));
        // Ряд `z = 1`, а не нулевой: нулевой — рамка мира (ADR-034).
        for x in 1..10u32 {
            w.queue_dig(x, 5, 1);
        }
        for round in 0..3 {
            w.flush();
            let got: Vec<u32> = w.edits().iter().map(|e| e.x).collect();
            assert_eq!(got, vec![round * 3 + 1, round * 3 + 2, round * 3 + 3]);
        }
    }

    /// Слой изменений растёт только там, где копали.
    #[test]
    fn diff_layer_grows_only_where_dug() {
        let mut w = world();
        assert_eq!(w.diff_bytes(), 0);
        w.queue_dig(1, 1, 1);
        w.flush();
        let one = w.diff_bytes();
        assert!(one > 0);
        // Ещё одна правка в том же чанке не добавляет чанков.
        w.queue_dig(2, 1, 1);
        w.flush();
        assert_eq!(w.touched_chunks(), 1);
        assert_eq!(w.diff_bytes(), one);
    }

    /// **Рамка мира не копается** (ADR-034): дно и четыре стенки
    /// отбрасывают правку на постановке, а воксель рядом с рамкой
    /// снимается как любой другой.
    ///
    /// Проверяется по миру, а не по очереди: правка, попавшая
    /// в очередь и отброшенная дренажем, дала бы тот же мир, но
    /// заняла бы просмотр — и то, и другое видно только так.
    #[test]
    fn the_frame_does_not_dig() {
        let mut w = world();
        let (nx, nz) = (w.nx, w.nz);
        let frame = [
            (5, 0, 5),
            (0, 5, 5),
            (5, 5, 0),
            (nx - 1, 5, 5),
            (5, 5, nz - 1),
        ];
        for &(x, y, z) in &frame {
            assert!(w.on_frame(x, y, z));
            assert!(w.solid(x, y, z), "сцена: ({x}, {y}, {z}) не порода");
            w.queue_dig(x, y, z);
        }
        assert_eq!(w.queued(), 0, "правки в рамку попали в очередь");
        w.flush();
        for &(x, y, z) in &frame {
            assert!(w.solid(x, y, z), "рамка снята в ({x}, {y}, {z})");
        }
        // Соседний с рамкой воксель — обычный.
        let inner = [
            (5, 1, 5),
            (1, 5, 5),
            (5, 5, 1),
            (nx - 2, 5, 5),
            (5, 5, nz - 2),
        ];
        for &(x, y, z) in &inner {
            assert!(!w.on_frame(x, y, z));
            w.queue_dig(x, y, z);
        }
        w.flush();
        for &(x, y, z) in &inner {
            assert!(
                !w.solid(x, y, z),
                "воксель у рамки не снялся в ({x}, {y}, {z})"
            );
        }
    }
}

#[cfg(test)]
mod fill_tests {
    use super::*;

    /// Рельеф с пещерами: поверхность ступенями, под ней дыры. Пещеры
    /// нужны, чтобы объём не был функцией одной высоты — иначе тест
    /// не отличил бы колонку от повоксельного обхода.
    struct Holey;

    impl Generator for Holey {
        fn material(&self, x: u32, y: u32, z: u32) -> Mat {
            let h = 20 + (x / 5) % 7 + (z / 3) % 5;
            if y >= h || (x * 7 + y * 13 + z * 3).is_multiple_of(11) {
                return AIR;
            }
            (1 + (x + y + z) % 3) as Mat
        }
    }

    /// Повоксельный обход — эталон: так объём строился до ADR-228.
    fn reference(nx: u32, ny: u32, nz: u32, g: &dyn Generator) -> Vec<u64> {
        let wx = nx.div_ceil(64);
        let mut bits = vec![0u64; (wx * ny * nz) as usize];
        for z in 0..nz {
            for y in 0..ny {
                let row = ((y * nz + z) * wx) as usize;
                for x in 0..nx {
                    if g.material(x, y, z) != AIR {
                        bits[row + (x >> 6) as usize] |= 1u64 << (x & 63);
                    }
                }
            }
        }
        bits
    }

    /// **Колоночная сборка совпадает с повоксельной до бита, при любом
    /// числе потоков.** Размеры нарочно не кратны ни слову, ни полосе:
    /// 150 по `x` — два слова с хвостом в 22 бита, 37 по `z` — полосы
    /// неравной ширины, и больше потоков, чем полос, тоже бывает.
    #[test]
    fn the_column_fill_matches_the_voxel_walk_on_any_thread_count() {
        let (nx, ny, nz) = (150u32, 40u32, 37u32);
        let want = reference(nx, ny, nz, &Holey);
        assert!(
            want.iter().any(|&w| w != 0) && want.iter().any(|&w| w != u64::MAX),
            "эталон однороден — сверять нечего"
        );
        for threads in [1usize, 2, 3, 8, 64] {
            let got = fill_bits(nx, ny, nz, nx.div_ceil(64), &Holey, threads);
            assert_eq!(
                got, want,
                "потоков {threads}: объём разошёлся с повоксельным"
            );
        }
    }

    /// **Мир из готового объёма отвечает так же, как построенный.**
    /// Это и есть контракт кэша карты (ADR-228).
    #[test]
    fn a_world_from_bits_answers_like_a_generated_one() {
        let (nx, ny, nz) = (70u32, 20u32, 33u32);
        let a = World::new(nx, ny, nz, 16, Box::new(Holey));
        let b = World::from_bits(nx, ny, nz, 16, Box::new(Holey), a.bits().to_vec())
            .expect("длина объёма верна");
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    assert_eq!(a.solid(x, y, z), b.solid(x, y, z), "воксел {x} {y} {z}");
                }
            }
        }
        assert!(
            World::from_bits(nx, ny, nz, 16, Box::new(Holey), vec![0; 5]).is_none(),
            "объём не той длины принят"
        );
    }

    /// Inclusive volume queries agree with independent per-voxel reads.
    #[test]
    fn any_solid_box_matches_per_voxel_queries_at_word_and_world_edges() {
        struct Sparse;
        impl Generator for Sparse {
            fn material(&self, x: u32, y: u32, z: u32) -> Mat {
                if (x.is_multiple_of(31) && y == 2 && z == 3)
                    || (x == 128 && y == 4 && z == 6)
                    || (x == 149 && y == 0 && z == 0)
                {
                    1
                } else {
                    AIR
                }
            }
        }
        for nx in [1, 63, 64, 65, 129, 150] {
            let w = World::new(nx, 5, 7, 64, Box::new(Sparse));
            let reference = |lo: [u32; 3], hi: [u32; 3]| {
                (lo[1]..=hi[1].min(w.ny - 1)).any(|y| {
                    (lo[2]..=hi[2].min(w.nz - 1))
                        .any(|z| (lo[0]..=hi[0].min(w.nx - 1)).any(|x| w.solid(x, y, z)))
                })
            };
            // The sole occupied voxel lies in the final partial word or
            // on the final Y/Z row; an early head hit cannot hide a bad tail.
            for (lo, hi) in [
                ([0, 4, 6], [149, 4, 6]),
                ([125, 4, 6], [128, 4, 6]),
                ([129, 0, 0], [149, 0, 0]),
            ] {
                assert_eq!(w.any_solid_box(lo, hi), reference(lo, hi));
            }
            let mut rng = fx::rng::Rng::new(u64::from(nx), 335);
            for _ in 0..2000 {
                let size = [nx, 5, 7];
                let lo = size.map(|n| rng.below(n + 3));
                let hi = [0, 1, 2].map(|a| {
                    if rng.below(5) == 0 {
                        rng.below(size[a] + 3)
                    } else {
                        lo[a] + rng.below(160)
                    }
                });
                assert_eq!(
                    w.any_solid_box(lo, hi),
                    reference(lo, hi),
                    "nx={nx} {lo:?}..{hi:?}"
                );
            }
            for x in [0, 1, 31, 62, 63, 64, 65, 127, 128, 149, nx, u32::MAX] {
                for n in [0, 1, 2, 63, 64, 65, 129, u32::MAX] {
                    let lo = [x, 0, 0];
                    let hi = [x.saturating_add(n), u32::MAX, u32::MAX];
                    assert_eq!(w.any_solid_box(lo, hi), reference(lo, hi));
                }
            }
        }
    }

    #[test]
    fn any_solid_box_reads_same_tick_additions_and_removals() {
        struct Empty;
        impl Generator for Empty {
            fn material(&self, _: u32, _: u32, _: u32) -> Mat {
                AIR
            }
        }
        let mut w = World::new(150, 5, 7, 64, Box::new(Empty));
        let lo = [62, 1, 2];
        let hi = [129, 3, 4];
        assert!(!w.any_solid_box(lo, hi));
        w.begin_tick();
        for x in [63, 64, 128] {
            w.queue_edit(Edit::put(x, 2, 3, 1));
        }
        w.flush();
        assert!(w.any_solid_box(lo, hi));
        for x in [63, 64, 128] {
            w.queue_dig(x, 2, 3);
        }
        w.flush();
        assert!(!w.any_solid_box(lo, hi));
    }

    /// **Слово занятости совпадает с побитовым опросом** — на стыке
    /// слов, у края мира и при укороченном запросе.
    #[test]
    fn solid_bits_agree_with_solid() {
        let (nx, ny, nz) = (150u32, 30u32, 20u32);
        let w = World::new(nx, ny, nz, 16, Box::new(Holey));
        for z in 0..nz {
            for y in 0..ny {
                for x in (0..nx).step_by(7).chain([63, 64, 127, 128, 149]) {
                    for n in [1u32, 5, 10, 63, 64, 200] {
                        let v = w.solid_bits(x, y, z, n);
                        for i in 0..64u32 {
                            let want = i < n && w.solid(x + i, y, z);
                            assert_eq!((v >> i) & 1 != 0, want, "x {x} y {y} z {z} n {n} бит {i}");
                        }
                    }
                }
            }
        }
        assert_eq!(w.solid_bits(nx, 0, 0, 8), 0);
        assert_eq!(w.solid_bits(0, ny, 0, 8), 0);
        assert_eq!(w.solid_bits(0, 0, nz, 8), 0);
        assert_eq!(w.solid_bits(0, 0, 0, 0), 0);
    }

    #[test]
    fn chunk_epoch_tracks_committed_mutations_resets_and_loads_without_wire_changes() {
        let mut w = World::new(64, 64, 64, 64, Box::new(Holey));
        let c0 = w.chunk_of(4, 4, 4).unwrap();
        let c1 = w.chunk_of(40, 4, 40).unwrap();
        assert_eq!(w.chunk_epoch(c0), 1);
        assert_eq!(w.chunk_epoch(c1), 1);

        // Pre-installing an exact generator chunk does not change voxel materials.
        let built = w.build_chunk(c0);
        w.install_chunk(c0, built);
        assert_eq!(w.chunk_epoch(c0), 1);

        // A no-op edit leaves chunk_epoch unchanged; a real edit bumps only that chunk.
        let cur = w.material(4, 4, 4);
        w.queue_edit(Edit::put(4, 4, 4, cur));
        w.flush();
        assert_eq!(w.chunk_epoch(c0), 1);

        w.queue_edit(Edit::put(4, 4, 4, cur ^ 3));
        w.flush();
        let e0_after_edit = w.chunk_epoch(c0);
        assert!(e0_after_edit > 1);
        assert_eq!(w.chunk_epoch(c1), 1);

        // Sparse restore_pristine bumps epochs cleanly.
        let e1_before = w.chunk_epoch(c1);
        w.restore_pristine();
        assert!(w.chunk_epoch(c0) > e0_after_edit);
        assert!(w.chunk_epoch(c1) > e1_before);

        // Full-column reset_dirty=None path and load also bump epochs monotonically.
        w.queue_edit(Edit::put(40, 4, 40, 7));
        w.flush();
        let mut blob = fx::blob::Blob::new();
        w.save(&mut blob);
        w.reset_dirty = None;
        let before_full_reset = w.chunk_epoch(c1);
        w.restore_pristine();
        assert!(w.chunk_epoch(c1) > before_full_reset);

        let before_load_0 = w.chunk_epoch(c0);
        let before_load_1 = w.chunk_epoch(c1);
        assert!(w.load(&mut fx::blob::Scan::new(&blob.v)));
        assert!(w.chunk_epoch(c0) > before_load_0);
        assert!(w.chunk_epoch(c1) > before_load_1);
        let mut blob2 = fx::blob::Blob::new();
        w.save(&mut blob2);
        assert_eq!(blob.v, blob2.v);
    }

    #[test]
    fn published_chunk_handoff_skips_replica_cold_chunk_materialization() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingGen {
            calls: Arc<AtomicUsize>,
        }
        impl Generator for CountingGen {
            fn material(&self, x: u32, y: u32, z: u32) -> Mat {
                self.calls.fetch_add(1, Ordering::Relaxed);
                if y < 12 {
                    if (x + z) % 3 == 0 { 6 } else { 1 }
                } else {
                    AIR
                }
            }
            fn column(&self, x: u32, z: u32, y0: u32, out: &mut [Mat]) {
                self.calls.fetch_add(1, Ordering::Relaxed);
                let mat = if (x + z) % 3 == 0 { 6 } else { 1 };
                for (i, dst) in out.iter_mut().enumerate() {
                    *dst = if y0 + i as u32 <= 11 { mat } else { AIR };
                }
            }
        }

        let worker_calls = Arc::new(AtomicUsize::new(0));
        let replica_calls = Arc::new(AtomicUsize::new(0));
        let slow_calls = Arc::new(AtomicUsize::new(0));
        let mut worker = World::new(
            96,
            64,
            96,
            100_000,
            Box::new(CountingGen {
                calls: Arc::clone(&worker_calls),
            }),
        );
        let mut replica = World::new(
            96,
            64,
            96,
            100_000,
            Box::new(CountingGen {
                calls: Arc::clone(&replica_calls),
            }),
        );
        let mut replica_slow = World::new(
            96,
            64,
            96,
            100_000,
            Box::new(CountingGen {
                calls: Arc::clone(&slow_calls),
            }),
        );

        // Reset generator counters after initial occupancy build.
        replica_calls.store(0, Ordering::Relaxed);
        slow_calls.store(0, Ordering::Relaxed);

        // Authoritative worker digs, replaces, and fills across 4 cold chunks.
        for &(x, z) in &[(10, 10), (42, 10), (10, 42), (42, 42)] {
            worker.queue_dig(x, 11, z);
            worker.queue_dig(x, 10, z);
            worker.queue_edit(Edit::put(x, 8, z, 2)); // solid -> solid replacement
            worker.queue_edit(Edit::put(x + 1, 14, z, 3)); // air -> solid fill raising ceiling
        }
        worker.flush();

        let mut published_chunks = Vec::new();
        worker.collect_edited_chunks(worker.edits(), &mut published_chunks);
        assert_eq!(published_chunks.len(), 4);

        replica.apply_published_edits_with_chunks(
            worker.edits(),
            &published_chunks,
            worker.queued(),
        );
        replica_slow.apply_published_edits(worker.edits(), worker.queued());

        assert_eq!(
            replica_calls.load(Ordering::Relaxed),
            0,
            "replica must perform ZERO procedural generator calls when authoritative Arc<Paletted> chunks are handed off"
        );
        assert!(
            slow_calls.load(Ordering::Relaxed) >= 4 * 32 * 32,
            "legacy path without chunks materializes 4 cold chunks via generator"
        );
        assert_eq!(replica.touched_chunks(), worker.touched_chunks());
        assert_eq!(replica.bits(), worker.bits());
        assert_eq!(replica.edits(), worker.edits());
        for &(x, z) in &[(10, 10), (42, 10), (10, 42), (42, 42)] {
            assert_eq!(replica.column_ceiling(x, z), worker.column_ceiling(x, z));
            assert_eq!(
                replica.column_ceiling(x + 1, z),
                worker.column_ceiling(x + 1, z)
            );
            for y in 0..20 {
                assert_eq!(replica.material(x, y, z), worker.material(x, y, z));
                assert_eq!(replica.material(x + 1, y, z), worker.material(x + 1, y, z));
            }
        }
        let mut r_blob = fx::blob::Blob::new();
        let mut slow_blob = fx::blob::Blob::new();
        replica.save(&mut r_blob);
        replica_slow.save(&mut slow_blob);
        assert_eq!(
            r_blob.v, slow_blob.v,
            "fast Arc<Paletted> handoff must be bit-exact with legacy apply_published_edits"
        );
    }

    #[test]
    fn lower_floor_clearance_detects_underpass_and_tunnel_floor_with_headroom() {
        struct Flat16;
        impl Generator for Flat16 {
            fn material(&self, _: u32, y: u32, _: u32) -> Mat {
                if y < 16 { 1 } else { AIR }
            }
        }
        let mut w = World::new(64, 96, 64, 100_000, Box::new(Flat16));
        // Build an elevated bridge deck at y = 44..50 over x = 20..44, z = 20..44 (28-cell headroom).
        for z in 20..44 {
            for x in 20..44 {
                for y in 44..50 {
                    w.queue_edit(Edit::put(x, y, z, 3));
                }
            }
        }
        // Build a low slab at y = 26..30 (only 10-cell clearance -> too low for 20-cell vehicle).
        for z in 4..14 {
            for x in 4..14 {
                for y in 26..30 {
                    w.queue_edit(Edit::put(x, y, z, 2));
                }
            }
        }
        // Add crushable foliage (mat 4) underneath part of the bridge at (32, 16..20, 32).
        for y in 16..20 {
            w.queue_edit(Edit::put(32, y, 32, 4));
        }
        while w.has_pending_edits() {
            w.flush();
        }

        // Open ground returns None (zero overhead on flat maps).
        assert_eq!(w.lower_floor_clearance(54, 54, 20, 16, 8, 16, &[4, 5]), None);
        // Under the elevated rail bridge: finds floor y=16 and roof y=44!
        assert_eq!(
            w.lower_floor_clearance(30, 30, 20, 16, 8, 16, &[4, 5]),
            Some((16, 44, [u16::MAX, 0]))
        );
        // Yielding foliage beneath the bridge is skipped as crushable span `[16, 19]`.
        assert_eq!(
            w.lower_floor_clearance(32, 32, 20, 16, 8, 16, &[4, 5]),
            Some((16, 44, [16, 19]))
        );
        // A unit high above (ref_y = 48, max_drop = 16 -> search_lo = 32) never snaps down to y = 16!
        assert_eq!(w.lower_floor_clearance(30, 30, 20, 48, 8, 16, &[4, 5]), None);
        // Under the low slab with only 10-cell air gap: rejected for 20-cell headroom!
        assert_eq!(w.lower_floor_clearance(8, 8, 20, 16, 8, 16, &[4, 5]), None);
    }
}
