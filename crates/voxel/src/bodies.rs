//! Динамические тела: отделившийся кусок, который падает.
//!
//! Модель Teardown — **множество небольших томов вместо одного
//! большого** (`docs/04-world.md`). Кусок, отделившийся от опоры,
//! перестаёт быть частью мира и становится телом со своим смещением.
//!
//! **Падение проверяется тестом XZ-столбцов, а не широкой фазой**
//! (ADR-037): для каждого занятого столба тела спрашивается, свободен
//! ли воксель под его нижним. Столбов у тела десятки, а не тысячи,
//! и широкая фаза здесь дороже самого теста.
//!
//! **Юнит, стоявший на куске, едет на нём вниз** (ADR-099). Привязка —
//! состояние симуляции и входит в хеш; отвязка при приземлении.
//!
//! **Лимит тел жёсткий.** Кусок, которому не хватило места, не падает,
//! а остаётся в мире: это заметно игроку, но детерминировано, а
//! «иногда падает, иногда нет» — десинк.

use crate::store::{Mat, AIR, CS};
use crate::World;
use fx::Fx;
use std::collections::BTreeMap;

/// Воксель тела в его собственных координатах плюс материал.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BodyVoxel {
    pub x: u16,
    pub y: u16,
    pub z: u16,
    pub mat: Mat,
}

#[derive(Clone, Debug)]
pub struct Body {
    /// Устойчивый номер тела.
    ///
    /// Ссылаться на тело **индексом в списке нельзя**: приземлившееся
    /// тело уходит из списка сдвигом, и все индексы за ним съезжают.
    /// В D-2 из-за этого наездники после первой посадки начинали
    /// следовать за чужим телом, а отчёт о высоте падения показывал
    /// два воксела вместо четырнадцати (ADR-118).
    pub id: u64,
    /// Мировая позиция начала координат тела.
    pub ox: i64,
    pub oy: i64,
    pub oz: i64,
    pub voxels: Vec<BodyVoxel>,
    /// Габарит по X и Z — для теста столбцов.
    pub sx: u16,
    pub sz: u16,
    /// Нижний занятый воксель каждого столба, `u16::MAX` — столб пуст.
    floor: Vec<u16>,
    /// Derived from voxels, never a new field in the saved wire format.
    height: u16,
    roof: Vec<u16>,
    /// Derived per-material voxel counts, sorted by material ID.
    material_counts: Vec<(Mat, u32)>,
    /// Derived per-layer displaced cells (`solid + enclosed 6-connected cavities`), never on wire.
    displaced_by_y: Vec<u32>,
    displaced_cells: u64,
    /// Сколько вокселей тело уже пролетело. Из этого считается урон
    /// при приземлении (ADR-036).
    pub fallen: u32,
    /// Вертикальная скорость, вокселей **за тик**. Растёт на тяготение
    /// каждый тик полёта (ADR-174): канон обещал телам падение
    /// «по вертикали с ускорением в `Fx`» (`docs/04-world.md`)
    /// с самого начала.
    pub vy: Fx,
    /// Дробная часть высоты. Первую треть секунды свободного падения
    /// скорость меньше воксела за тик, и без дробной части тело
    /// не тронулось бы с места вовсе.
    pub fy: Fx,
    /// Rotation of a fractured plate in binary turns (65536 = one turn).
    /// Axis 0 keeps the cheap vertical-only path used by ordinary debris.
    pub tilt_axis: u8,
    pub tilt_angle: i32,
    pub tilt_speed: i32,
    pub pivot_x: u16,
    pub pivot_z: u16,
    /// Тело только что отвалилось и в этом тике ещё не падает.
    ///
    /// Пауза минимум в один тик нужна порядку фаз: между отрывом
    /// и падением кто-то должен успеть посадить на кусок наездников,
    /// а внутри одного тика такого места нет. Отставание
    /// детерминированное и одинаковое у всех (ADR-133). При неполном
    /// дренаже правок тело ждёт удаления исходных ячеек (ADR-345).
    pub fresh: bool,
    pub resting: bool,
    /// Derived non-serialized flag: true while external buoyancy holds a body
    /// stationary at its waterline (`oy` unchanged, `vy == 0`, `tilt_speed == 0`).
    pub buoyant_rest: bool,
    /// Юниты, едущие на теле. Индексы во внешнем массиве юнитов;
    /// смысл им придаёт `sim-core`, телу они безразличны.
    pub riders: Vec<u32>,
}

fn count_materials(voxels: &[BodyVoxel]) -> Vec<(Mat, u32)> {
    let mut counts: Vec<(Mat, u32)> = Vec::new();
    for v in voxels {
        if let Some(entry) = counts.iter_mut().find(|(m, _)| *m == v.mat) {
            entry.1 += 1;
        } else {
            counts.push((v.mat, 1));
        }
    }
    counts.sort_unstable_by_key(|&(m, _)| m);
    counts
}

/// Computes exact per-vertical-slice displaced volume (`solid voxels + enclosed
/// 6-connected interior cavities`) for Archimedes buoyancy without counting open
/// exterior air inside sparse wireframes or masted rafts.
fn compute_displaced_by_y(
    voxels: &[BodyVoxel],
    sx: u16,
    sz: u16,
    height: u16,
) -> (Vec<u32>, u64) {
    let (nx, ny, nz) = (usize::from(sx), usize::from(height), usize::from(sz));
    if nx == 0 || ny == 0 || nz == 0 || voxels.is_empty() {
        return (Vec::new(), 0);
    }
    let mut by_y = vec![0u32; ny];
    let box_vol = nx.saturating_mul(ny).saturating_mul(nz);
    // An enclosed 6-connected cavity requires at least 3 cells per axis and >= 6 solid walls.
    if nx >= 3 && ny >= 3 && nz >= 3 && voxels.len() >= 6 && box_vol <= 262_144 {
        let words = box_vol.div_ceil(64);
        let mut solid = vec![0u64; words];
        let idx = |x: usize, y: usize, z: usize| (y * nz + z) * nx + x;
        for v in voxels {
            let (x, y, z) = (usize::from(v.x), usize::from(v.y), usize::from(v.z));
            if x < nx && y < ny && z < nz {
                let i = idx(x, y, z);
                let mask = 1u64 << (i & 63);
                if (solid[i >> 6] & mask) == 0 {
                    solid[i >> 6] |= mask;
                    by_y[y] += 1;
                }
            }
        }
        let mut ext = vec![0u64; words];
        let mut stack = Vec::with_capacity(nx * nz * 2 + ny * (nx + nz) * 2);
        let mut try_seed = |x: usize, y: usize, z: usize| {
            let i = idx(x, y, z);
            let w = i >> 6;
            let mask = 1u64 << (i & 63);
            if ((solid[w] | ext[w]) & mask) == 0 {
                ext[w] |= mask;
                stack.push([x as u16, y as u16, z as u16]);
            }
        };
        for z in 0..nz {
            for x in 0..nx {
                try_seed(x, 0, z);
                try_seed(x, ny - 1, z);
            }
        }
        for y in 1..ny - 1 {
            for x in 0..nx {
                try_seed(x, y, 0);
                try_seed(x, y, nz - 1);
            }
            for z in 1..nz - 1 {
                try_seed(0, y, z);
                try_seed(nx - 1, y, z);
            }
        }
        while let Some([cx, cy, cz]) = stack.pop() {
            let (x, y, z) = (usize::from(cx), usize::from(cy), usize::from(cz));
            let neighbors = [
                x.checked_sub(1).map(|nx0| (nx0, y, z)),
                (x + 1 < nx).then_some((x + 1, y, z)),
                y.checked_sub(1).map(|ny0| (x, ny0, z)),
                (y + 1 < ny).then_some((x, y + 1, z)),
                z.checked_sub(1).map(|nz0| (x, y, nz0)),
                (z + 1 < nz).then_some((x, y, z + 1)),
            ];
            for (qx, qy, qz) in neighbors.into_iter().flatten() {
                let i = idx(qx, qy, qz);
                let w = i >> 6;
                let mask = 1u64 << (i & 63);
                if ((solid[w] | ext[w]) & mask) == 0 {
                    ext[w] |= mask;
                    stack.push([qx as u16, qy as u16, qz as u16]);
                }
            }
        }
        for y in 1..ny - 1 {
            for z in 1..nz - 1 {
                for x in 1..nx - 1 {
                    let i = idx(x, y, z);
                    let w = i >> 6;
                    let mask = 1u64 << (i & 63);
                    if ((solid[w] | ext[w]) & mask) == 0 {
                        by_y[y] += 1;
                    }
                }
            }
        }
    } else {
        for v in voxels {
            let y = usize::from(v.y);
            if y < ny {
                by_y[y] += 1;
            }
        }
    }
    let total = by_y.iter().map(|&n| u64::from(n)).sum();
    (by_y, total)
}

impl Body {
    /// Derived per-material voxel counts, exact and O(1) to query per tick.
    pub fn material_counts(&self) -> &[(Mat, u32)] {
        debug_assert_eq!(
            self.material_counts,
            count_materials(&self.voxels),
            "Body::material_counts out of sync with Body::voxels"
        );
        &self.material_counts
    }
    /// Total displaced cells (`solid voxels + enclosed 6-connected cavities`), O(1) per tick.
    #[inline]
    pub fn displaced_cells(&self) -> u64 {
        debug_assert_eq!(
            (self.displaced_by_y.clone(), self.displaced_cells),
            compute_displaced_by_y(&self.voxels, self.sx, self.sz, self.height),
            "Body::displaced_by_y out of sync with Body::voxels"
        );
        self.displaced_cells
    }
    /// Displaced cells (`solid + enclosed cavity`) at local layer `y` (`0..height`), O(1).
    #[inline]
    pub fn displaced_at_y(&self, y: u32) -> u32 {
        self.displaced_by_y.get(y as usize).copied().unwrap_or(0)
    }
    /// Собрать тело из мировых вокселей. Сами воксели из мира
    /// **не снимаются** — это делает вызывающий, вместе с правками.
    pub fn from_world_cells(w: &World, cells: &[(u32, u32, u32)]) -> Option<Body> {
        if cells.is_empty() {
            return None;
        }
        let (mut x0, mut y0, mut z0) = (u32::MAX, u32::MAX, u32::MAX);
        let (mut x1, mut z1) = (0u32, 0u32);
        for &(x, y, z) in cells {
            x0 = x0.min(x);
            y0 = y0.min(y);
            z0 = z0.min(z);
            x1 = x1.max(x);
            z1 = z1.max(z);
        }
        let (sx, sz) = ((x1 - x0 + 1) as u16, (z1 - z0 + 1) as u16);
        let mut floor = vec![u16::MAX; sx as usize * sz as usize];
        let mut roof = vec![0; sx as usize * sz as usize];
        let mut voxels = Vec::with_capacity(cells.len());
        let mut height = 0;
        for &(x, y, z) in cells {
            let (lx, ly, lz) = ((x - x0) as u16, (y - y0) as u16, (z - z0) as u16);
            height = height.max(ly.saturating_add(1));
            let index = lz as usize * sx as usize + lx as usize;
            roof[index] = roof[index].max(ly.saturating_add(1));
            voxels.push(BodyVoxel {
                x: lx,
                y: ly,
                z: lz,
                mat: w.material(x, y, z),
            });
            let c = &mut floor[lz as usize * sx as usize + lx as usize];
            *c = (*c).min(ly);
        }
        // Порядок вокселей задаётся входом, а вход — обходом ступени B,
        // который детерминирован. Сортировать не нужно и нельзя:
        // сортировка скрыла бы недетерминированный вход, а не починила.
        let material_counts = count_materials(&voxels);
        let (displaced_by_y, displaced_cells) =
            compute_displaced_by_y(&voxels, sx, sz, height);
        Some(Body {
            // Номер выдаёт Bodies::detach: тело само его не знает.
            id: 0,
            fresh: true,
            ox: x0 as i64,
            oy: y0 as i64,
            oz: z0 as i64,
            voxels,
            sx,
            sz,
            floor,
            height,
            roof,
            material_counts,
            displaced_by_y,
            displaced_cells,
            fallen: 0,
            vy: Fx::ZERO,
            fy: Fx::ZERO,
            tilt_axis: 0,
            tilt_angle: 0,
            tilt_speed: 0,
            pivot_x: 0,
            pivot_z: 0,
            resting: false,
            buoyant_rest: false,
            riders: Vec::new(),
        })
    }

    /// Source digs can span several bounded world flushes. Neither gravity
    /// nor another collapse pass may consume the same cells while they drain.
    pub fn awaiting_removal(&self, w: &World) -> bool {
        !self.resting
            && self.fallen == 0
            && w.has_pending_transfer_source_removals()
            && self.voxels.iter().any(|v| {
                let (x, y, z) = (
                    self.ox + i64::from(v.x),
                    self.oy + i64::from(v.y),
                    self.oz + i64::from(v.z),
                );
                x >= 0
                    && y >= 0
                    && z >= 0
                    && w.has_pending_transfer_dig(x as u32, y as u32, z as u32)
            })
    }

    pub fn height(&self) -> u16 {
        self.height
    }
    /// Conservative world bounds; rolling rocks can extend beyond their
    /// original unrotated footprint.
    pub fn bounds(&self) -> ([i64; 3], [i64; 3]) {
        if self.tilt_axis < 3 {
            return (
                [self.ox, self.oy, self.oz],
                [
                    self.ox + i64::from(self.sx),
                    self.oy + i64::from(self.height),
                    self.oz + i64::from(self.sz),
                ],
            );
        }
        let centre = [
            self.ox + i64::from(self.sx / 2),
            self.oy + i64::from(self.height / 2),
            self.oz + i64::from(self.sz / 2),
        ];
        if self.tilt_axis == 3 {
            let radius = i64::from(self.sz / 2 + self.height / 2) + 2;
            (
                [self.ox, centre[1] - radius, centre[2] - radius],
                [
                    self.ox + i64::from(self.sx),
                    centre[1] + radius,
                    centre[2] + radius,
                ],
            )
        } else {
            let radius = i64::from(self.sx / 2 + self.height / 2) + 2;
            (
                [centre[0] - radius, centre[1] - radius, self.oz],
                [
                    centre[0] + radius,
                    centre[1] + radius,
                    self.oz + i64::from(self.sz),
                ],
            )
        }
    }
    /// Only the bounded buoyancy path uses this exact upward collision test.
    pub fn can_rise(&self, w: &World) -> bool {
        if (self.tilt_axis == 0 || self.tilt_angle == 0)
            && self
                .roof
                .iter()
                .zip(&self.floor)
                .map(|(&hi, &lo)| {
                    if hi == 0 {
                        0
                    } else {
                        usize::from(hi.saturating_sub(lo))
                    }
                })
                .sum::<usize>()
                == self.voxels.len()
        {
            return self
                .roof
                .iter()
                .enumerate()
                .filter(|(_, h)| **h > 0)
                .all(|(i, &h)| {
                    let x = self.ox + (i % usize::from(self.sx)) as i64;
                    let z = self.oz + (i / usize::from(self.sx)) as i64;
                    let y = self.oy + i64::from(h);
                    x >= 0
                        && z >= 0
                        && y >= 0
                        && x < i64::from(w.nx)
                        && z < i64::from(w.nz)
                        && y < i64::from(w.ny)
                        && !w.solid(x as u32, y as u32, z as u32)
                });
        }
        self.voxels.iter().all(|&v| {
            let (x, y, z) = self.world_of(v);
            x >= 0
                && y >= 0
                && z >= 0
                && x < i64::from(w.nx)
                && y + 1 < i64::from(w.ny)
                && z < i64::from(w.nz)
                && !w.solid(x as u32, (y + 1) as u32, z as u32)
        })
    }

    /// Stable content and pose hashes for derived walker foot-support caching.
    pub fn support_fingerprints(&self) -> (u64, u64) {
        let mix = |h: u64, v: u64| (h ^ v).wrapping_mul(0x100000001b3);
        let mut content = mix(0xcbf29ce484222325, self.voxels.len() as u64);
        content = mix(content, u64::from(self.sx) | (u64::from(self.sz) << 16) | (u64::from(self.height) << 32));
        for &(mat, count) in &self.material_counts {
            content = mix(content, u64::from(mat) | (u64::from(count) << 16));
        }
        let mut pose = mix(0xcbf29ce484222325, self.ox as u64);
        pose = mix(pose, self.oy as u64);
        pose = mix(pose, self.oz as u64);
        pose = mix(pose, self.fy.raw() as u64);
        pose = mix(pose, u64::from(self.tilt_axis));
        pose = mix(pose, self.tilt_angle as u64);
        pose = mix(pose, u64::from(self.pivot_x) | (u64::from(self.pivot_z) << 16));
        (content, pose)
    }

    /// Visits occupied world `(x, z)` spans `[low_y, top_y]` (`top_y` exclusive) in world units.
    pub fn visit_world_columns(&self, mut f: impl FnMut(i32, i32, u16, u16)) {
        if self.voxels.is_empty() {
            return;
        }
        if self.tilt_axis == 0 || self.tilt_angle == 0 {
            let sx = usize::from(self.sx);
            for lz in 0..usize::from(self.sz) {
                for lx in 0..sx {
                    let idx = lz * sx + lx;
                    let lo_local = self.floor[idx];
                    let hi_local = self.roof[idx];
                    if lo_local == u16::MAX || hi_local == 0 {
                        continue;
                    }
                    let wx = self.ox + lx as i64;
                    let wz = self.oz + lz as i64;
                    let wy0 = self.oy + i64::from(lo_local);
                    let wy1 = self.oy + i64::from(hi_local);
                    if wy1 <= 0
                        || wx < i64::from(i32::MIN)
                        || wx > i64::from(i32::MAX)
                        || wz < i64::from(i32::MIN)
                        || wz > i64::from(i32::MAX)
                    {
                        continue;
                    }
                    let y0 = wy0.clamp(0, i64::from(u16::MAX - 1)) as u16;
                    let y1 = wy1.clamp(i64::from(y0) + 1, i64::from(u16::MAX)) as u16;
                    f(wx as i32, wz as i32, y0, y1);
                }
            }
            return;
        }
        for &v in &self.voxels {
            let (wx, wy, wz) = self.world_of(v);
            if wy < 0
                || wx < i64::from(i32::MIN)
                || wx > i64::from(i32::MAX)
                || wz < i64::from(i32::MIN)
                || wz > i64::from(i32::MAX)
            {
                continue;
            }
            let y0 = wy.clamp(0, i64::from(u16::MAX - 1)) as u16;
            let y1 = y0.saturating_add(1);
            f(wx as i32, wz as i32, y0, y1);
        }
    }

    /// Contact point of one footprint column, in stable linear order.
    /// Empty columns return None; used by the shared material contact phase.
    pub fn floor_contact(&self, column: usize) -> Option<[i64; 3]> {
        let y = *self.floor.get(column)?;
        if y == u16::MAX {
            return None;
        }
        let (x, y, z) = self.world_of(BodyVoxel {
            x: (column % usize::from(self.sx)) as u16,
            y,
            z: (column / usize::from(self.sx)) as u16,
            mat: 0,
        });
        Some([x, y, z])
    }

    /// Может ли тело опуститься на воксель. Тест XZ-столбцов (ADR-037).
    pub fn can_fall(&self, w: &World) -> bool {
        if self.oy <= 0 {
            return false;
        }
        // Rolling rocks can turn their former side into the lowest surface.
        // Their bounded compact voxel set is checked instead of stale columns.
        if self.tilt_axis >= 3 {
            return self.voxels.iter().all(|&v| {
                let (x, y, z) = self.world_of(v);
                x >= 1
                    && y >= 1
                    && z >= 1
                    && x < i64::from(w.nx) - 1
                    && z < i64::from(w.nz) - 1
                    && y < i64::from(w.ny)
                    && !w.solid(x as u32, (y - 1) as u32, z as u32)
            });
        }
        for lz in 0..self.sz {
            for lx in 0..self.sx {
                let f = self.floor[lz as usize * self.sx as usize + lx as usize];
                if f == u16::MAX {
                    continue;
                }
                let (x, y0, z) = self.world_of(BodyVoxel {
                    x: lx,
                    y: f,
                    z: lz,
                    mat: 0,
                });
                let y = y0 - 1;
                if x < 0 || y < 0 || z < 0 {
                    return false;
                }
                if w.solid(x as u32, y as u32, z as u32) {
                    return false;
                }
            }
        }
        true
    }

    /// True if [`Self::can_fall`] already holds in `w` right now (before queued
    /// edits drain) OR will hold in the projected post-drain state of `w` once
    /// currently queued `transfers` and `queue` edits drain.
    ///
    /// Current and projected support states are evaluated separately across the
    /// whole footprint so a queued support swap (digging foot A while filling
    /// empty foot B in the same drain) is never misclassified as transient.
    pub fn can_fall_after_pending_digs(&self, w: &World) -> bool {
        self.can_fall(w) || (w.has_pending_edits() && self.can_fall_projected(w))
    }

    fn can_fall_projected(&self, w: &World) -> bool {
        if self.oy <= 0 {
            return false;
        }
        if self.tilt_axis >= 3 {
            return self.voxels.iter().all(|&v| {
                let (x, y, z) = self.world_of(v);
                x >= 1
                    && y >= 1
                    && z >= 1
                    && x < i64::from(w.nx) - 1
                    && z < i64::from(w.nz) - 1
                    && y < i64::from(w.ny)
                    && !w.projected_solid(x as u32, (y - 1) as u32, z as u32)
            });
        }
        for lz in 0..self.sz {
            for lx in 0..self.sx {
                let f = self.floor[lz as usize * self.sx as usize + lx as usize];
                if f == u16::MAX {
                    continue;
                }
                let (x, y0, z) = self.world_of(BodyVoxel {
                    x: lx,
                    y: f,
                    z: lz,
                    mat: 0,
                });
                let y = y0 - 1;
                if x < 0 || y < 0 || z < 0 {
                    return false;
                }
                if w.projected_solid(x as u32, y as u32, z as u32) {
                    return false;
                }
            }
        }
        true
    }

    /// Мировые координаты воксела тела.
    pub fn world_of(&self, v: BodyVoxel) -> (i64, i64, i64) {
        if self.tilt_axis >= 3 && self.tilt_angle != 0 {
            let s = fx::angle::sin(self.tilt_angle);
            let c = fx::angle::cos(self.tilt_angle);
            let round = |a: Fx| (a.raw() + (1i64 << 31)) >> 32;
            let cx = i32::from(self.sx) / 2;
            let cy = i32::from(self.height) / 2;
            let cz = i32::from(self.sz) / 2;
            let x = Fx::from_int(i32::from(v.x) - cx);
            let y = Fx::from_int(i32::from(v.y) - cy);
            let z = Fx::from_int(i32::from(v.z) - cz);
            if self.tilt_axis == 3 {
                return (
                    self.ox + i64::from(v.x),
                    self.oy + i64::from(cy) + round(y.mul(c).sub(z.mul(s))),
                    self.oz + i64::from(cz) + round(y.mul(s).add(z.mul(c))),
                );
            }
            return (
                self.ox + i64::from(cx) + round(x.mul(c).sub(y.mul(s))),
                self.oy + i64::from(cy) + round(x.mul(s).add(y.mul(c))),
                self.oz + i64::from(v.z),
            );
        }
        if self.tilt_axis != 0 && self.tilt_angle != 0 {
            let s = fx::angle::sin(self.tilt_angle);
            let c = fx::angle::cos(self.tilt_angle);
            let round = |a: Fx| (a.raw() + (1i64 << 31)) >> 32;
            if self.tilt_axis == 1 {
                let z = Fx::from_int(i32::from(v.z) - i32::from(self.pivot_z));
                let y = Fx::from_int(i32::from(v.y));
                return (
                    self.ox + i64::from(v.x),
                    self.oy + round(y.mul(c).sub(z.mul(s))),
                    self.oz + i64::from(self.pivot_z) + round(y.mul(s).add(z.mul(c))),
                );
            }
            let x = Fx::from_int(i32::from(v.x) - i32::from(self.pivot_x));
            let y = Fx::from_int(i32::from(v.y));
            return (
                self.ox + i64::from(self.pivot_x) + round(x.mul(c).sub(y.mul(s))),
                self.oy + round(x.mul(s).add(y.mul(c))),
                self.oz + i64::from(v.z),
            );
        }
        (
            self.ox + v.x as i64,
            self.oy + v.y as i64,
            self.oz + v.z as i64,
        )
    }

    /// A detached plate tips toward its unsupported edge while gravity
    /// translates it. The hinge is the edge still adjacent to the roof.
    pub fn tilt(&mut self, axis: u8, direction: i32) {
        self.tilt_axis = axis;
        self.tilt_speed = direction.signum();
        self.pivot_x = if direction > 0 { self.sx - 1 } else { 0 };
        self.pivot_z = if direction < 0 { self.sz - 1 } else { 0 };
    }

    fn advance_tilt(&mut self, gravity: Fx) {
        if self.tilt_axis == 0 || self.tilt_axis >= 3 {
            return;
        }
        let lever = if self.tilt_axis == 1 {
            self.sz
        } else {
            self.sx
        };
        // Thin plate about an edge: angular acceleration is proportional
        // to g / lever length (3g/2L for a uniform rectangular plate).
        // 15645 converts radians to 16-bit turns and includes 3/2.
        let acceleration = gravity
            .mul(Fx::from_int(15_645))
            .div(Fx::from_int(i32::from(lever).max(1)))
            .to_int_trunc()
            .max(1);
        self.tilt_speed =
            (self.tilt_speed + self.tilt_speed.signum() * acceleration).clamp(-120, 120);
        self.tilt_angle = (self.tilt_angle + self.tilt_speed).clamp(-12_000, 12_000);
    }
}

/// Что случилось с телами за тик.
#[derive(Clone, Copy, Default, Debug)]
pub struct BodyStats {
    pub spawned: usize,
    pub fell: usize,
    pub landed: usize,
    pub alive: usize,
    /// Куски, которым не хватило лимита и которые остались в мире.
    pub refused: usize,
    /// Воксели приземлившихся тел, которым не нашлось свободной клетки:
    /// столб полон до потолка мира (ADR-442).
    pub spilled: usize,
}

/// Клетки, уже занятые на этом шаге: ждущие передачи в мир и запекание
/// приземлившихся тел (ADR-442). По чанкам, битом на клетку.
#[derive(Default)]
struct Marks(BTreeMap<(u32, u32, u32), Box<[u64; CS * CS * CS / 64]>>);

impl Marks {
    /// Отметки ждущих передач: положенное в очередь передач займёт
    /// клетку раньше запекания.
    fn of_lane(w: &World) -> Marks {
        let mut m = Marks::default();
        for e in w.transfers() {
            m.put(e.x, e.y, e.z, e.mat != AIR);
        }
        m
    }

    fn at(x: u32, y: u32, z: u32) -> ((u32, u32, u32), usize, u64) {
        let c = CS as u32;
        let i = ((y % c * c + z % c) * c + x % c) as usize;
        ((x / c, y / c, z / c), i >> 6, 1 << (i & 63))
    }

    fn get(&self, x: u32, y: u32, z: u32) -> bool {
        let (k, w, m) = Marks::at(x, y, z);
        self.0.get(&k).is_some_and(|b| b[w] & m != 0)
    }

    fn put(&mut self, x: u32, y: u32, z: u32, on: bool) {
        let (k, w, m) = Marks::at(x, y, z);
        let b = self
            .0
            .entry(k)
            .or_insert_with(|| Box::new([0; CS * CS * CS / 64]));
        if on {
            b[w] |= m;
        } else {
            b[w] &= !m;
        }
    }
}

/// Клетка, в которую ложится воксель приземлившегося тела (ADR-442).
///
/// Своя, если свободна; у наклонённой плиты — соседняя в плоскости
/// наклона, куда округление поворота никого не положило; иначе —
/// выше по столбу. Свободна клетка внутри мира и не на рамке, пустая
/// в мире и не занятая на этом шаге: запекание ничего не затирает —
/// ни породу, ни соседа по телу, ни ждущую передачу. Рамка и то, что
/// за краем мира, сдвигаются внутрь. `None` — столб полон до потолка.
fn landing_cell(w: &World, marks: &Marks, axis: u8, p: (i64, i64, i64)) -> Option<[u32; 3]> {
    if w.nx < 3 || w.nz < 3 || w.ny < 2 {
        return None;
    }
    let x = p.0.clamp(1, i64::from(w.nx) - 2) as u32;
    let y = p.1.clamp(1, i64::from(w.ny) - 1) as u32;
    let z = p.2.clamp(1, i64::from(w.nz) - 2) as u32;
    let free = |x: u32, y: u32, z: u32| {
        (1..w.nx - 1).contains(&x)
            && (1..w.ny).contains(&y)
            && (1..w.nz - 1).contains(&z)
            && !w.solid(x, y, z)
            && !marks.get(x, y, z)
    };
    if free(x, y, z) {
        return Some([x, y, z]);
    }
    if axis != 0 {
        // Вниз, в стороны по оси наклона, вверх.
        for (along, dy) in [(0i32, -1i32), (-1, 0), (1, 0), (0, 1)] {
            let (ny, a) = (y.wrapping_add_signed(dy), along);
            let (nx, nz) = if axis == 1 || axis == 3 {
                (x, z.wrapping_add_signed(a))
            } else {
                (x.wrapping_add_signed(a), z)
            };
            if free(nx, ny, nz) {
                return Some([nx, ny, nz]);
            }
        }
    }
    (y + 1..w.ny)
        .find(|&yy| free(x, yy, z))
        .map(|yy| [x, yy, z])
}

#[derive(Clone)]
pub struct Bodies {
    pub list: Vec<Body>,
    /// Жёсткий потолок числа живых тел.
    pub max_bodies: usize,
    /// Ускорение свободного падения, вокселей **за тик в квадрате**.
    ///
    /// Приходит снаружи уже переведённым: тело не знает ни про частоту
    /// тика, ни про `data/sim.ron`. Число то же самое, что у юнита
    /// (ADR-173) — иначе юнит и кусок, отвалившиеся вместе,
    /// разъезжаются в воздухе.
    pub gravity: Fx,
    pub refused: usize,
    /// Следующий свободный номер. Растёт монотонно и не переиспользуется:
    /// номер, выданный дважды, — та же ловушка, что индекс.
    next_id: u64,
    /// Номера тел, отвалившихся с последней очистки списка. Тот, кто
    /// сажает на них наездников, читает отсюда.
    pub spawned: Vec<u64>,
    /// Что приземлилось на последнем шаге. Тело к этому моменту уже
    /// ушло из списка, а вызывающему нужно знать, сколько оно пролетело
    /// и кто на нём ехал: снимок, снятый до шага, отстаёт на тик.
    pub landed_log: Vec<Landed>,
}

/// Тяготение для тестов крейта: земное при тридцати тиках в секунду.
///
/// Литерал здесь законен и в `data/sim.ron` не смотрит: игровое число
/// живёт там (ADR-173), а крейту `voxel` про тот файл знать нечем —
/// он получает уже переведённое ускорение снаружи. Это оснастка,
/// а не баланс.
#[cfg(test)]
pub(crate) fn test_gravity() -> Fx {
    Fx::from_ratio(20, 30 * 30)
}

/// Приземлившееся тело — то, что от него осталось знать.
#[derive(Clone, Debug)]
pub struct Landed {
    pub id: u64,
    /// Сколько вокселей тело пролетело за всю жизнь.
    pub fallen: u32,
    /// Где оно легло.
    pub oy: i64,
    pub riders: Vec<u32>,
}

impl Bodies {
    pub fn new(max_bodies: usize, gravity: Fx) -> Bodies {
        Bodies {
            list: Vec::new(),
            max_bodies,
            gravity,
            refused: 0,
            next_id: 1,
            spawned: Vec::new(),
            landed_log: Vec::new(),
        }
    }

    /// Allocate a fresh deterministic body ID when splitting a detached
    /// component into disconnected cohesive islands.
    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Unrotated origin cells of active unfallen bodies (`!resting && fallen == 0`),
    /// used when upgrading pre-ADR-431 (`version < 41`) snapshots to `transfers`.
    pub fn pending_origin_cells(&self) -> std::collections::BTreeSet<[u32; 3]> {
        let mut out = std::collections::BTreeSet::new();
        for b in &self.list {
            if !b.resting && b.fallen == 0 {
                for v in &b.voxels {
                    let (x, y, z) = (
                        b.ox + i64::from(v.x),
                        b.oy + i64::from(v.y),
                        b.oz + i64::from(v.z),
                    );
                    if x >= 0 && y >= 0 && z >= 0 {
                        out.insert([x as u32, y as u32, z as u32]);
                    }
                }
            }
        }
        out
    }

    /// Оторвать кусок от мира: снять его воксели и завести тело.
    ///
    /// Возвращает `false`, если лимит исчерпан — тогда кусок остаётся
    /// в мире нетронутым.
    pub fn detach(&mut self, w: &mut World, cells: &[(u32, u32, u32)]) -> bool {
        if self.list.len() >= self.max_bodies {
            self.refused += 1;
            return false;
        }
        // A frame cell's dig never lands (ADR-034): the body would wait
        // for it for ever. The collapse anchors what touches the frame
        // (ADR-433); anyone else asking gets a refusal.
        if cells.iter().any(|&(x, y, z)| w.on_frame(x, y, z)) {
            return false;
        }
        let Some(mut b) = Body::from_world_cells(w, cells) else {
            return false;
        };
        b.id = self.next_id;
        self.next_id += 1;
        self.spawned.push(b.id);
        // Its cells leave the world in the same drain, ahead of any
        // backlog of orders (ADR-431): behind one a digger could take a
        // cell the body will bake back when it lands.
        for &(x, y, z) in cells {
            w.queue_transfer(crate::Edit::dig(x, y, z));
        }
        self.list.push(b);
        true
    }

    /// Один шаг падения всех тел. Приземлившиеся запекаются обратно
    /// в мир **через очередь правок**, а не записью напрямую: иначе
    /// рендер и связность не увидят появления материи.
    ///
    /// **Падение ускоряется** (ADR-174), и опора при этом
    /// не проскакивается: тело опускается по вокселю, спрашивая
    /// `can_fall` перед каждым, — на четырёх вокселях за тик проверка
    /// только конечной высоты пропустила бы три пола из четырёх.
    pub fn step(&mut self, w: &mut World) -> BodyStats {
        self.step_supported(w, |_, _| false)
    }
    /// External medium may damp or support a body without baking it into a wall.
    pub fn step_supported(
        &mut self,
        w: &mut World,
        supports: impl FnMut(&mut Body, &World) -> bool,
    ) -> BodyStats {
        self.step_contact(w, supports, |_, _| false)
    }
    /// Resolve a new floor contact before baking, including contacts reached
    /// midway through this tick's swept fall. The medium hook still runs once.
    pub fn step_contact(
        &mut self,
        w: &mut World,
        mut supports: impl FnMut(&mut Body, &World) -> bool,
        mut contact: impl FnMut(&mut Body, &mut World) -> bool,
    ) -> BodyStats {
        let mut st = BodyStats::default();
        let mut marks: Option<Marks> = None;
        self.landed_log.clear();
        let mut i = 0;
        while i < self.list.len() {
            if self.list[i].fresh {
                // Отвалилось в этом тике: падать начнёт со следующего.
                self.list[i].fresh = false;
                i += 1;
                continue;
            }
            if self.list[i].resting {
                // A retained rotated body remains a body, so it can resume
                // falling when its supporting terrain is removed.
                if !self.list[i].can_fall(w) {
                    i += 1;
                    continue;
                }
                self.list[i].resting = false;
                self.list[i].buoyant_rest = false;
            }
            if self.list[i].awaiting_removal(w) {
                i += 1;
                continue;
            }
            let prev_oy = self.list[i].oy;
            if supports(&mut self.list[i], w) {
                self.list[i].buoyant_rest =
                    self.list[i].oy == prev_oy && self.list[i].vy == Fx::ZERO;
                i += 1;
                continue;
            }
            self.list[i].buoyant_rest = false;
            if self.list[i].vy < Fx::ZERO {
                let b = &mut self.list[i];
                b.vy = b.vy.add(self.gravity);
                let nf = b.fy.add(b.vy);
                let n = nf.to_int_trunc();
                b.fy = nf.sub(Fx::from_int(n));
                for _ in 0..n.saturating_neg().max(0) {
                    if !b.can_rise(w) {
                        b.vy = Fx::ZERO;
                        b.fy = Fx::ZERO;
                        break;
                    }
                    b.oy += 1;
                    st.fell += 1;
                }
                i += 1;
                continue;
            }
            self.list[i].advance_tilt(self.gravity);
            if self.list[i].can_fall(w) {
                // Скорость растёт на тяготение, высота — на скорость.
                // Пока скорость меньше воксела за тик, тело стоит
                // на месте и копит дробную часть: так выглядит первая
                // треть секунды свободного падения.
                let g = self.gravity;
                let b = &mut self.list[i];
                b.vy = b.vy.add(g);
                let nf = b.fy.add(b.vy);
                let n = nf.to_int_trunc();
                b.fy = nf.sub(Fx::from_int(n));
                let mut moved = 0;
                while moved < n && self.list[i].can_fall(w) {
                    self.list[i].oy -= 1;
                    self.list[i].fallen += 1;
                    moved += 1;
                }
                if moved > 0 {
                    st.fell += 1;
                }
                if moved == n {
                    i += 1;
                    continue;
                }
                // Упёрлись посреди шага: приземление здесь, а не
                // на высоте, куда донесла бы скорость.
            }
            if contact(&mut self.list[i], w) {
                i += 1;
                continue;
            }
            if self.list[i].tilt_axis >= 3
                && self.list[i].tilt_angle != 0
                && self.list[i].riders.is_empty()
            {
                // Rounding each rotated voxel back to the world lattice
                // distorts a rolling rock and creates artificial gaps. Keep
                // its existing rigid mesh and authoritative local voxels.
                let b = &mut self.list[i];
                self.landed_log.push(Landed {
                    id: b.id,
                    fallen: b.fallen,
                    oy: b.oy,
                    riders: Vec::new(),
                });
                b.resting = true;
                b.vy = Fx::ZERO;
                b.fy = Fx::ZERO;
                b.tilt_speed = 0;
                st.landed += 1;
                i += 1;
                continue;
            }
            {
                // Приземление: запечь обратно и убрать тело.
                let b = self.list.swap_remove_stable(i);
                self.landed_log.push(Landed {
                    id: b.id,
                    fallen: b.fallen,
                    oy: b.oy,
                    riders: b.riders.clone(),
                });
                // Back into the world in the same drain (ADR-431),
                // each voxel into a cell of its own (ADR-442).
                let marks = marks.get_or_insert_with(|| Marks::of_lane(w));
                for v in &b.voxels {
                    match landing_cell(w, marks, b.tilt_axis, b.world_of(*v)) {
                        Some([x, y, z]) => {
                            marks.put(x, y, z, true);
                            w.queue_transfer(crate::Edit::put(x, y, z, v.mat));
                        }
                        None => st.spilled += 1,
                    }
                }
                st.landed += 1;
            }
        }
        st.alive = self.list.len();
        st.refused = self.refused;
        st
    }

    /// Место тела в списке по устойчивому номеру. Тел десятки,
    /// поэтому перебор — и он же снимает вопрос о порядке.
    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.list.iter().position(|b| b.id == id)
    }

    /// Записать тела в буфер (ADR-229).
    ///
    /// Пишется всё, включая `next_id`: номер не переиспользуется,
    /// и загруженная партия, начавшая раздавать номера заново,
    /// выдала бы наездникам чужое тело — ровно то, от чего лечил
    /// ADR-118.
    ///
    /// `landed_log` и `spawned` живут один тик, но пишутся тоже:
    /// сохранение снимается **между** тиками, а «почти пустой список»
    /// это тоже состояние.
    ///
    /// Потолок тел и тяготение **не пишутся**: это игровые числа
    /// из `data/*.ron` (ADR-140, ADR-173), а не состояние партии.
    /// Их ставит тот, кто собирает тела, и после загрузки тоже.
    pub fn save(&self, b: &mut fx::blob::Blob) {
        b.usize(self.refused);
        b.u64(self.next_id);
        b.u64s(&self.spawned);
        b.u32(self.list.len() as u32);
        for bd in &self.list {
            b.u64(bd.id);
            b.i64(bd.ox);
            b.i64(bd.oy);
            b.i64(bd.oz);
            b.u16(bd.sx);
            b.u16(bd.sz);
            b.u32(bd.fallen);
            b.fx(bd.vy);
            b.fx(bd.fy);
            b.u8(bd.tilt_axis);
            b.i32(bd.tilt_angle);
            b.i32(bd.tilt_speed);
            b.u16(bd.pivot_x);
            b.u16(bd.pivot_z);
            b.bool(bd.fresh);
            b.bool(bd.resting);
            b.u16s(&bd.floor);
            b.u32s(&bd.riders);
            b.u32(bd.voxels.len() as u32);
            for v in &bd.voxels {
                b.u16(v.x);
                b.u16(v.y);
                b.u16(v.z);
                b.u16(v.mat);
            }
        }
        b.u32(self.landed_log.len() as u32);
        for l in &self.landed_log {
            b.u64(l.id);
            b.u32(l.fallen);
            b.i64(l.oy);
            b.u32s(&l.riders);
        }
    }

    pub fn load(&mut self, s: &mut fx::blob::Scan) -> bool {
        self.load_version(s, true)
    }

    /// Saves written before articulated plates have no angular fields.
    pub fn load_version(&mut self, s: &mut fx::blob::Scan, tilted: bool) -> bool {
        self.refused = s.usize();
        self.next_id = s.u64();
        self.spawned = s.u64s();
        let n = s.list(48);
        self.list.clear();
        for _ in 0..n {
            let id = s.u64();
            let (ox, oy, oz) = (s.i64(), s.i64(), s.i64());
            let (sx, sz) = (s.u16(), s.u16());
            let fallen = s.u32();
            let (vy, fy) = (s.fx(), s.fx());
            let (tilt_axis, tilt_angle, tilt_speed, pivot_x, pivot_z) = if tilted {
                (s.u8(), s.i32(), s.i32(), s.u16(), s.u16())
            } else {
                (0, 0, 0, 0, 0)
            };
            let (fresh, resting) = (s.bool(), s.bool());
            let floor = s.u16s();
            let riders = s.u32s();
            let nv = s.list(8);
            let voxels: Vec<BodyVoxel> = (0..nv)
                .map(|_| BodyVoxel {
                    x: s.u16(),
                    y: s.u16(),
                    z: s.u16(),
                    mat: s.u16(),
                })
                .collect();
            let height = voxels
                .iter()
                .map(|v| v.y.saturating_add(1))
                .max()
                .unwrap_or(0);
            let mut roof = vec![0; usize::from(sx) * usize::from(sz)];
            for v in &voxels {
                let i = usize::from(v.z) * usize::from(sx) + usize::from(v.x);
                if let Some(h) = roof.get_mut(i) {
                    *h = (*h).max(v.y.saturating_add(1));
                }
            }
            let material_counts = count_materials(&voxels);
            let (displaced_by_y, displaced_cells) =
                compute_displaced_by_y(&voxels, sx, sz, height);
            self.list.push(Body {
                roof,
                height,
                material_counts,
                displaced_by_y,
                displaced_cells,
                id,
                ox,
                oy,
                oz,
                voxels,
                sx,
                sz,
                floor,
                fallen,
                vy,
                fy,
                tilt_axis,
                tilt_angle,
                tilt_speed,
                pivot_x,
                pivot_z,
                fresh,
                resting,
                buoyant_rest: false,
                riders,
            });
        }
        let nl = s.list(20);
        self.landed_log.clear();
        for _ in 0..nl {
            self.landed_log.push(Landed {
                id: s.u64(),
                fallen: s.u32(),
                oy: s.i64(),
                riders: s.u32s(),
            });
        }
        s.ok()
    }
}

/// Удаление из списка тел — **сдвигом, а не `swap_remove`**.
///
/// `swap_remove` переставляет соседей и молча меняет исход ничьей
/// в запросах вида «первое тело в радиусе» (`CLAUDE.md`). Тел десятки,
/// сдвиг дешёв, и цена определённости здесь равна нулю.
trait StableRemove {
    fn swap_remove_stable(&mut self, i: usize) -> Body;
}

impl StableRemove for Vec<Body> {
    fn swap_remove_stable(&mut self, i: usize) -> Body {
        self.remove(i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::AIR;
    use crate::Generator;

    struct Flat {
        floor: u32,
    }
    impl Generator for Flat {
        fn material(&self, _x: u32, y: u32, _z: u32) -> Mat {
            if y < self.floor {
                2
            } else {
                AIR
            }
        }
    }

    fn world() -> World {
        World::new(32, 32, 32, 100_000, Box::new(Flat { floor: 4 }))
    }

    #[test]
    fn rotated_rock_keeps_shape_and_can_fall_again_after_support_is_removed() {
        let mut w = world();
        let cells = put_box(&mut w, [10, 12, 10], [13, 15, 13], 3);
        let mut bodies = Bodies::new(8, test_gravity());
        assert!(bodies.detach(&mut w, &cells));
        w.flush();
        let original = bodies.list[0].voxels.clone();
        bodies.list[0].tilt_axis = 4;
        bodies.list[0].tilt_angle = 4096;
        for _ in 0..100 {
            bodies.step(&mut w);
            w.flush();
            if bodies.list[0].resting {
                break;
            }
        }
        let b = &bodies.list[0];
        assert!(b.resting);
        assert_eq!(b.voxels, original);
        assert_eq!((b.tilt_axis, b.tilt_angle), (4, 4096));
        assert_eq!(
            count(&w, 3),
            0,
            "rotated voxels must not be baked into the grid"
        );
        let initial_y = b.oy;
        let mut bytes = fx::blob::Blob::new();
        bodies.save(&mut bytes);
        let mut restored = Bodies::new(8, test_gravity());
        assert!(restored.load(&mut fx::blob::Scan::new(&bytes.v)));
        assert!(restored.list[0].resting);
        assert_eq!(restored.list[0].voxels, original);
        assert_eq!(restored.list[0].tilt_angle, 4096);
        for x in 1..31 {
            for z in 1..31 {
                w.queue_edit(crate::Edit::dig(x, 3, z));
            }
        }
        w.flush();
        for _ in 0..15 {
            bodies.step(&mut w);
            w.flush();
        }
        assert!(
            bodies.list[0].oy < initial_y,
            "rock did not react to removed support"
        );
        assert_eq!(bodies.list[0].voxels, original);
    }

    /// Кусок, оторванный над полом, падает ровно до пола и запекается.
    /// Материя при этом сохраняется: сколько сняли, столько и вернули.
    #[test]
    fn a_detached_block_falls_to_the_floor_and_bakes_back() {
        let mut w = world();
        // Поставить кубик 2×2×2 на высоте 10.
        for z in 10..12 {
            for y in 10..12 {
                for x in 10..12 {
                    w.queue_edit(crate::Edit::put(x, y, z, 3));
                }
            }
        }
        w.flush();
        let cells: Vec<(u32, u32, u32)> = (10..12)
            .flat_map(|z| (10..12).flat_map(move |y| (10..12).map(move |x| (x, y, z))))
            .collect();

        let mut bodies = Bodies::new(64, test_gravity());
        assert!(bodies.detach(&mut w, &cells));
        w.flush();
        for &(x, y, z) in &cells {
            assert!(!w.solid(x, y, z), "кусок не снят из мира");
        }

        let mut steps = 0;
        loop {
            let st = bodies.step(&mut w);
            w.flush();
            steps += 1;
            if st.alive == 0 {
                break;
            }
            assert!(steps < 100, "тело не приземлилось");
        }
        // Пол на высоте 4, значит низ кубика встаёт на 4.
        let mut solid = 0;
        for z in 10..12 {
            for y in 4..6 {
                for x in 10..12 {
                    solid += w.solid(x, y, z) as u32;
                }
            }
        }
        assert_eq!(solid, 8, "кубик не восстановился на полу");
    }

    /// **Отрыв уходит из мира одним дренажем, каков бы ни был потолок
    /// правок** (ADR-431), и тело падает со следующего шага, без лишнего
    /// тика. Прежде клетки уходили по одной за дренаж, и тело их ждало.
    #[test]
    fn a_detachment_leaves_the_world_in_one_drain_whatever_the_ceiling() {
        let mut w = world();
        let cells: Vec<_> = (10..12)
            .flat_map(|z| (10..12).flat_map(move |y| (10..12).map(move |x| (x, y, z))))
            .collect();
        for &(x, y, z) in &cells {
            w.queue_edit(crate::Edit::put(x, y, z, 3));
        }
        w.flush();
        w.max_edits_per_tick = 1;
        let mut bodies = Bodies::new(8, Fx::ONE);
        assert!(bodies.detach(&mut w, &cells));
        bodies.step(&mut w);
        assert!(
            bodies.list[0].awaiting_removal(&w),
            "the cells left before a drain"
        );
        w.flush();
        assert_eq!(w.queued(), 0, "the ceiling held a cell of the body back");
        assert!(!bodies.list[0].awaiting_removal(&w));
        bodies.step(&mut w);
        assert_eq!(bodies.list[0].fallen, 1, "extra delay after source cleared");
    }

    /// Тело, стоящее на полу, не падает вовсе.
    #[test]
    fn a_resting_block_does_not_fall() {
        let mut w = world();
        let cells: Vec<(u32, u32, u32)> = vec![(5, 4, 5), (6, 4, 5)];
        for &(x, y, z) in &cells {
            w.queue_edit(crate::Edit::put(x, y, z, 3));
        }
        w.flush();
        let mut bodies = Bodies::new(64, test_gravity());
        bodies.detach(&mut w, &cells);
        w.flush();
        // Первый шаг свежее тело пропускает: падать оно начинает
        // со следующего тика (ADR-133).
        let st = bodies.step(&mut w);
        assert_eq!(st.fell, 0);
        assert_eq!(st.landed, 0, "свежее тело не двигается в свой тик");
        let st = bodies.step(&mut w);
        assert_eq!(st.fell, 0);
        assert_eq!(st.landed, 1, "тело должно лечь, не пролетев ни воксела");
    }

    /// **Лимит жёсткий.** Кусок сверх лимита остаётся в мире целым:
    /// «иногда падает, иногда нет» — это разное состояние у разных
    /// клиентов.
    #[test]
    fn the_body_limit_is_hard_and_the_rock_stays() {
        let mut w = world();
        let mut bodies = Bodies::new(2, test_gravity());
        for k in 0..5u32 {
            let cells = vec![(5 + k, 10, 5)];
            w.queue_edit(crate::Edit::put(5 + k, 10, 5, 3));
            w.flush();
            let ok = bodies.detach(&mut w, &cells);
            w.flush();
            if k < 2 {
                assert!(ok, "кусок {k} должен был оторваться");
            } else {
                assert!(!ok, "кусок {k} прошёл сверх лимита");
                assert!(w.solid(5 + k, 10, 5), "отказанный кусок исчез из мира");
            }
        }
        assert_eq!(bodies.refused, 3);
    }

    /// Мир повыше: падению нужна высота, а `world()` всего тридцать
    /// два воксела в потолке.
    fn tall_world() -> World {
        World::new(32, 64, 32, 100_000, Box::new(Flat { floor: 4 }))
    }

    /// Собрать кубик 2x2x2 на высоте `at` и оторвать его от мира.
    fn cube_at(w: &mut World, bodies: &mut Bodies, at: u32) {
        let cells: Vec<(u32, u32, u32)> = (10..12)
            .flat_map(|z| (at..at + 2).flat_map(move |y| (10..12).map(move |x| (x, y, z))))
            .collect();
        for &(x, y, z) in &cells {
            w.queue_edit(crate::Edit::put(x, y, z, 3));
        }
        w.flush();
        assert!(bodies.detach(w, &cells), "кусок не оторвался");
        w.flush();
    }

    /// **Падение тела ускоряется** (ADR-174). Канон обещал телам падение
    /// «по вертикали с ускорением в `Fx`» (`docs/04-world.md`), а тело
    /// опускалось ровно на воксель за тик, сколько бы ни летело.
    ///
    /// Проверяется **форма**: первую половину высоты кусок летит вдвое
    /// дольше второй. У равномерного падения половины равны — на старом
    /// поведении тест падает.
    #[test]
    fn a_body_fall_speeds_up() {
        const FROM: i64 = 40;
        const FLOOR: i64 = 4;
        let half = FROM - (FROM - FLOOR) / 2;
        let mut w = tall_world();
        let mut bodies = Bodies::new(64, test_gravity());
        cube_at(&mut w, &mut bodies, FROM as u32);
        let (mut first, mut total, mut biggest) = (0, 0, 0);
        let mut prev = FROM;
        for _ in 0..400 {
            bodies.step(&mut w);
            w.flush();
            let Some(b) = bodies.list.first() else { break };
            biggest = biggest.max(prev - b.oy);
            prev = b.oy;
            total += 1;
            if prev > half {
                first = total;
            }
        }
        let second = total - first;
        assert!(
            first > 0 && second > 0,
            "тело не падало: {first} и {second} тиков"
        );
        assert!(
            first > second * 2,
            "первая половина высоты занята {first} шагов, вторая {second}: падение не ускоряется"
        );
        assert!(biggest > 1, "самый быстрый шаг дал {biggest} воксель");
    }

    /// **Пол не проскакивается на скорости.** При шести вокселях за тик
    /// проверка «свободен ли воксель под телом» один раз за тик уронила
    /// бы кусок сквозь пол на пять вокселей вглубь; тело обязано
    /// опускаться по вокселю, спрашивая опору перед каждым (ADR-174).
    ///
    /// Тяготение здесь вдвадцатеро земного — оснастка, а не баланс.
    #[test]
    fn a_fast_body_stops_at_the_first_floor_it_meets() {
        let mut w = tall_world();
        let mut bodies = Bodies::new(64, Fx::from_ratio(400, 30 * 30));
        cube_at(&mut w, &mut bodies, 40);
        let mut steps = 0;
        while !bodies.list.is_empty() && steps < 100 {
            bodies.step(&mut w);
            w.flush();
            steps += 1;
        }
        assert!(
            bodies.list.is_empty(),
            "тело не приземлилось за {steps} шагов"
        );
        assert!(
            steps < 20,
            "падение заняло {steps} шагов — тело не разогналось"
        );
        // Пол на высоте 4: низ кубика обязан встать ровно на него,
        // а не внутрь породы.
        let mut solid = 0;
        for z in 10..12 {
            for y in 4..6 {
                for x in 10..12 {
                    solid += w.solid(x, y, z) as u32;
                }
            }
        }
        assert_eq!(solid, 8, "кубик лёг не на пол: он провалился сквозь него");
        // И ничего не осталось выше: тело именно опустилось, а не
        // размазалось по дороге.
        let mut above = 0;
        for z in 10..12 {
            for y in 6..42 {
                for x in 10..12 {
                    above += w.solid(x, y, z) as u32;
                }
            }
        }
        assert_eq!(above, 0, "часть кубика осталась висеть в воздухе");
    }

    /// Падение детерминировано: два одинаковых прогона дают одинаковые
    /// позиции тел на каждом шаге.
    #[test]
    fn falling_is_deterministic() {
        let run = || -> Vec<(i64, i64, i64, u32)> {
            let mut w = world();
            let mut bodies = Bodies::new(64, test_gravity());
            for k in 0..6u32 {
                let cells: Vec<(u32, u32, u32)> = vec![(4 + k, 12 + k, 4), (5 + k, 12 + k, 4)];
                for &(x, y, z) in &cells {
                    w.queue_edit(crate::Edit::put(x, y, z, 3));
                }
                w.flush();
                bodies.detach(&mut w, &cells);
                w.flush();
            }
            let mut trace = Vec::new();
            for _ in 0..20 {
                bodies.step(&mut w);
                w.flush();
                for b in &bodies.list {
                    trace.push((b.ox, b.oy, b.oz, b.fallen));
                }
            }
            trace
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn tilted_plate_pose_survives_a_body_snapshot() {
        let mut w = world();
        let cells = [(10, 14, 10), (11, 14, 10), (12, 14, 10)];
        for &(x, y, z) in &cells {
            w.queue_edit(crate::Edit::put(x, y, z, 2));
        }
        w.flush();
        let mut a = Bodies::new(8, test_gravity());
        assert!(a.detach(&mut w, &cells));
        a.list[0].tilt(2, 1);
        a.list[0].tilt_angle = 4096;
        let mut blob = fx::blob::Blob::new();
        a.save(&mut blob);
        let mut b = Bodies::new(8, test_gravity());
        assert!(b.load(&mut fx::blob::Scan::new(&blob.v)));
        assert_eq!(b.list[0].tilt_angle, a.list[0].tilt_angle);
        assert_eq!(b.list[0].pivot_x, a.list[0].pivot_x);
        assert_eq!(
            b.list[0].world_of(b.list[0].voxels[0]),
            a.list[0].world_of(a.list[0].voxels[0])
        );
    }

    #[test]
    fn old_body_snapshot_starts_without_angular_motion() {
        let mut old = fx::blob::Blob::new();
        old.usize(0); // refused
        old.u64(2); // next id
        old.u64s(&[1]); // spawned
        old.u32(1); // one body
        old.u64(1);
        old.i64(10);
        old.i64(20);
        old.i64(30);
        old.u16(1);
        old.u16(1);
        old.u32(0);
        old.fx(Fx::ZERO);
        old.fx(Fx::ZERO);
        old.bool(false);
        old.bool(false);
        old.u16s(&[0]);
        old.u32s(&[]);
        old.u32(1);
        old.u16(0);
        old.u16(0);
        old.u16(0);
        old.u16(2);
        old.u32(0); // landed log
        let mut bodies = Bodies::new(8, test_gravity());
        assert!(bodies.load_version(&mut fx::blob::Scan::new(&old.v), false));
        assert_eq!(bodies.list[0].tilt_axis, 0);
        assert_eq!(
            bodies.list[0].world_of(bodies.list[0].voxels[0]),
            (10, 20, 30)
        );
    }

    fn count(w: &World, mat: Mat) -> usize {
        let mut n = 0;
        for z in 0..w.nz {
            for y in 0..w.ny {
                for x in 0..w.nx {
                    n += usize::from(w.material(x, y, z) == mat);
                }
            }
        }
        n
    }

    fn put_box(w: &mut World, lo: [u32; 3], hi: [u32; 3], mat: Mat) -> Vec<(u32, u32, u32)> {
        let mut cells = Vec::new();
        for z in lo[2]..hi[2] {
            for y in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    w.queue_edit(crate::Edit::put(x, y, z, mat));
                    cells.push((x, y, z));
                }
            }
        }
        w.flush();
        cells
    }

    fn land(w: &mut World, bodies: &mut Bodies) -> BodyStats {
        let mut total = BodyStats::default();
        for _ in 0..400 {
            let st = bodies.step(w);
            w.flush();
            total.landed += st.landed;
            total.spilled += st.spilled;
            if st.alive == 0 {
                return total;
            }
        }
        panic!("the body never landed");
    }

    /// **A tilted plate lands whole** (ADR-442). Rounding a turned grid
    /// sends two voxels to one cell and leaves another empty; the bake
    /// wrote the second voxel over the first, and the plate came down
    /// short of matter.
    #[test]
    fn a_tilted_plate_lands_whole() {
        let mut w = World::new(64, 48, 32, 100_000, Box::new(Flat { floor: 4 }));
        let cells = put_box(&mut w, [8, 24, 10], [40, 26, 18], 3);
        let mut bodies = Bodies::new(8, test_gravity());
        assert!(bodies.detach(&mut w, &cells));
        bodies.list[0].tilt(2, 1);
        w.flush();
        let st = land(&mut w, &mut bodies);
        assert_eq!(st.landed, 1);
        assert_eq!(st.spilled, 0);
        assert_eq!(
            count(&w, 3),
            cells.len(),
            "the plate lost matter as it baked"
        );
    }

    /// **A landing body does not erase what stands in its way** (ADR-442).
    /// A cell set inside the body's volume while it fell was overwritten
    /// by the bake; now the body's voxel goes up the column instead.
    #[test]
    fn a_landing_body_does_not_erase_what_stands_in_its_way() {
        let mut w = world();
        let cells = put_box(&mut w, [10, 4, 10], [12, 6, 12], 3);
        let mut bodies = Bodies::new(8, test_gravity());
        assert!(bodies.detach(&mut w, &cells));
        w.flush();
        // It has come down onto the floor; someone builds inside its
        // volume before it bakes.
        bodies.list[0].fallen = 1;
        w.queue_edit(crate::Edit::put(10, 5, 10, 4));
        w.flush();
        let st = land(&mut w, &mut bodies);
        assert_eq!(st.spilled, 0);
        assert_eq!(w.material(10, 5, 10), 4, "the bake overwrote the cell");
        assert_eq!(count(&w, 3), cells.len());
        assert_eq!(
            w.material(10, 6, 10),
            3,
            "the voxel did not go up its column"
        );
    }

    #[test]
    fn woken_unfallen_body_ignores_new_matter_in_drained_origin_cells() {
        let mut w = world();
        let cells = put_box(&mut w, [10, 4, 10], [12, 8, 12], 3);
        let mut bodies = Bodies::new(8, test_gravity());
        assert!(bodies.detach(&mut w, &cells));
        assert!(bodies.list[0].awaiting_removal(&w));
        w.flush();
        assert!(!bodies.list[0].awaiting_removal(&w));

        // Simulate a rotated body (`tilt_axis = 1`, tipped +Z by 66 deg so its
        // top rotated cells moved to `z > 11` while `fallen == 0`) that came to
        // rest, after which new re-baked matter occupied its unrotated top cell `(10, 7, 10)`.
        bodies.list[0].tilt_axis = 1;
        bodies.list[0].tilt_angle = 12_000;
        bodies.list[0].resting = true;
        w.queue_edit(crate::Edit::put(10, 7, 10, 1));
        w.flush();

        // Remove the floor beneath the rotated body so `Bodies::step` wakes it (`resting = false`).
        for z in 8..20 {
            for x in 8..16 {
                w.queue_dig(x, 3, z);
                w.queue_dig(x, 2, z);
            }
        }
        w.flush();

        // Also queue an unrelated ordinary conditional dig in `w.queue` at the
        // body's drained origin cell `(10, 6, 10)` and verify both live and
        // restored worlds do NOT treat ordinary queued digs as pending source transfers!
        w.queue_edit(crate::Edit::dig_if(10, 6, 10, 3));
        assert!(w.has_pending_dig(10, 6, 10));
        assert!(!w.has_pending_transfer_dig(10, 6, 10));
        bodies.list[0].resting = false;
        assert!(!bodies.list[0].awaiting_removal(&w));
        let mut wb = fx::blob::Blob::new();
        w.save(&mut wb);
        let mut w_restored = world();
        assert!(w_restored.load(&mut fx::blob::Scan::new(&wb.v)));
        assert!(w_restored.has_pending_dig(10, 6, 10));
        assert!(!bodies.list[0].awaiting_removal(&w_restored));

        let mut landed = 0;
        for _ in 0..120 {
            assert!(
                !bodies.list[0].awaiting_removal(&w),
                "new matter placed after source digs drained must not re-lock awaiting_removal"
            );
            let st = bodies.step(&mut w);
            w.flush();
            landed += st.landed;
            if st.alive == 0 {
                break;
            }
        }
        assert_eq!(landed, 1);
        assert!(bodies.list.is_empty());
    }

    fn saved_world_bytes(w: &World) -> Vec<u8> {
        let mut b = fx::blob::Blob::new();
        w.save(&mut b);
        w.save_transfers(&mut b);
        b.v
    }

    #[test]
    fn legacy_pre_v41_queued_body_digs_preserve_fifo_crushed_supports_and_survive_resave() {
        let mut w = world();
        // Build a weak support stump `[10, 4..12, 10]` (`Mat 3`) directly beneath a plate `[10, 12..15, 10]` (`Mat 5`).
        let stump = put_box(&mut w, [10, 4, 10], [11, 12, 11], 3);
        let cells = put_box(&mut w, [10, 12, 10], [11, 15, 11], 5);
        w.max_edits_per_tick = 1;
        // Pre-v41 queue layout: mining backlog -> crushed-support digs -> plate source digs.
        for x in 2..5 {
            w.queue_dig(x, 3, 2);
        }
        for &(x, y, z) in &stump {
            w.queue_dig(x, y, z);
        }
        let body = Body::from_world_cells(&w, &cells).unwrap();
        for &(x, y, z) in &cells {
            w.queue_dig(x, y, z);
        }
        let mut bodies = Bodies::new(8, test_gravity());
        bodies.list.push(body);
        bodies.list[0].fresh = false;

        // Tag pre-v41 body source digs in place without reordering `w.queue`.
        let origins = bodies.pending_origin_cells();
        w.tag_legacy_body_source_digs(&origins);
        assert_eq!(w.transfers_queued(), 0);
        assert!(bodies.list[0].awaiting_removal(&w));

        // Re-save as modern v41+ (`save` + `save_transfers`) and verify exact byte & step parity!
        let mut wb = fx::blob::Blob::new();
        w.save(&mut wb);
        let mut tb = fx::blob::Blob::new();
        w.save_transfers(&mut tb);
        let mut w_resaved = world();
        w_resaved.max_edits_per_tick = 1;
        assert!(w_resaved.load(&mut fx::blob::Scan::new(&wb.v)));
        assert!(w_resaved.load_transfers(&mut fx::blob::Scan::new(&tb.v)));
        let mut bodies_resaved = bodies.clone();
        assert_eq!(saved_world_bytes(&w), saved_world_bytes(&w_resaved));
        assert_eq!(w.bits(), w_resaved.bits());
        assert!(bodies_resaved.list[0].awaiting_removal(&w_resaved));

        // Drain the mining backlog and crushed-support stump one edit per tick:
        // the plate MUST wait in place until BOTH the stump AND its own source digs drain!
        for _ in 0..(3 + stump.len()) {
            bodies.step(&mut w);
            bodies_resaved.step(&mut w_resaved);
            assert_eq!(bodies.list[0].fallen, 0);
            assert_eq!(bodies_resaved.list[0].fallen, 0);
            w.flush();
            w_resaved.flush();
            assert_eq!(saved_world_bytes(&w), saved_world_bytes(&w_resaved));
            assert_eq!(w.bits(), w_resaved.bits());
        }
        // Now the stump is completely gone (`material(10, 4..12, 10) == 0`), so once the 3
        // plate source digs drain, the plate falls all the way to the floor (`y = 4..7`), NOT onto `y = 12`!
        let st1 = land(&mut w, &mut bodies);
        let st2 = land(&mut w_resaved, &mut bodies_resaved);
        assert_eq!(st1.landed, 1);
        assert_eq!(st2.landed, 1);
        assert_eq!(count(&w, 3), 0, "crushed stump must have drained");
        assert_eq!(count(&w, 5), 3);
        assert_eq!(
            w.material(10, 4, 10),
            5,
            "plate must land on floor y=4, not on un-drained stump y=12"
        );
        assert_eq!(w.bits(), w_resaved.bits());
    }

    #[test]
    fn legacy_pre_v41_chunk_boundary_materialize_cap_holds_plate_behind_deferred_stump() {
        struct StumpWorld;
        impl Generator for StumpWorld {
            fn material(&self, x: u32, y: u32, z: u32) -> Mat {
                if y < 4 {
                    2
                } else if x == 10 && z == 10 && (4..32).contains(&y) {
                    // Procedural support stump in untouched chunk `(0, 0, 0)`.
                    3
                } else if (64..68).contains(&x) && z == 10 && (4..8).contains(&y) {
                    // Procedural mining target in untouched chunk `(2, 0, 0)`.
                    4
                } else {
                    AIR
                }
            }
        }

        let make = |cap: usize| {
            let mut w = World::new(96, 64, 32, 64, Box::new(StumpWorld));
            w.max_materialize_per_tick = cap;
            w
        };
        let setup = |cap: usize| {
            let mut w = make(cap);
            // Place the plate in chunk `(0, 1, 0)` (`y = 32..35`) so `(0, 1, 0)` is
            // already built while chunk `(0, 0, 0)` holding the stump stays fresh.
            let plate = put_box(&mut w, [10, 32, 10], [11, 35, 11], 5);
            assert_eq!(w.touched_chunks(), 1);

            // Pre-v41 queue: fresh-chunk dig in `(2, 0, 0)` -> fresh-chunk stump digs
            // in `(0, 0, 0)` -> plate source digs in already-built `(0, 1, 0)` ->
            // immediate ordinary fill on the top plate cell `(10, 34, 10)`.
            w.queue_dig(65, 5, 10);
            for y in 4..32 {
                w.queue_dig(10, y, 10);
            }
            let body = Body::from_world_cells(&w, &plate).unwrap();
            for &(x, y, z) in &plate {
                w.queue_dig(x, y, z);
            }
            w.queue_edit(crate::Edit::put(10, 34, 10, 7));
            let mut bodies = Bodies::new(8, test_gravity());
            bodies.list.push(body);
            bodies.list[0].fresh = false;
            w.tag_legacy_body_source_digs(&bodies.pending_origin_cells());
            (w, bodies)
        };
        let (mut w, mut bodies) = setup(1);
        let (mut w_uncapped, mut bodies_uncapped) = setup(4);

        // Tick 1 spends the 1-chunk materialization cap on `(2, 0, 0)`, defers the
        // stump in `(0, 0, 0)`, and MUST defer BOTH the tagged plate digs in `(0, 1, 0)`
        // AND the ordinary fill queued behind them on `(10, 34, 10)`.
        w.begin_tick();
        bodies.step(&mut w);
        let st = w.flush();
        assert!(st.materialize_capped);
        assert!(
            bodies.list[0].awaiting_removal(&w),
            "plate source digs in built chunk (0,1,0) must not bypass deferred stump in (0,0,0)"
        );
        assert_eq!(
            w.material(10, 34, 10),
            5,
            "fill queued after deferred legacy source dig must not run ahead of it"
        );
        assert_eq!(bodies.list[0].fallen, 0);

        // Mid-drain modern v75 save + reload must preserve the deferred hold identically.
        let (mut wb, mut tb) = (fx::blob::Blob::new(), fx::blob::Blob::new());
        w.save(&mut wb);
        w.save_transfers(&mut tb);
        let mut w_mid = make(1);
        assert!(w_mid.load(&mut fx::blob::Scan::new(&wb.v)));
        assert!(w_mid.load_transfers(&mut fx::blob::Scan::new(&tb.v)));
        let mut bodies_mid = bodies.clone();
        assert!(bodies_mid.list[0].awaiting_removal(&w_mid));

        for _ in 0..400 {
            w.begin_tick();
            bodies.step(&mut w);
            w.flush();
            w_mid.begin_tick();
            bodies_mid.step(&mut w_mid);
            w_mid.flush();
            if bodies.list.is_empty() && bodies_mid.list.is_empty() {
                break;
            }
        }
        for _ in 0..400 {
            w_uncapped.begin_tick();
            bodies_uncapped.step(&mut w_uncapped);
            w_uncapped.flush();
            if bodies_uncapped.list.is_empty() && w_uncapped.queued() == 0 {
                break;
            }
        }
        assert!(bodies.list.is_empty() && bodies_mid.list.is_empty() && bodies_uncapped.list.is_empty());
        assert_eq!(count(&w, 3), 0, "stump in (0,0,0) must have drained completely");
        assert_eq!(
            w.material(10, 4, 10),
            5,
            "plate must land on floor y=4, never on the deferred stump at y=32"
        );
        assert_eq!(
            w.material(10, 34, 10),
            7,
            "fill queued behind legacy source dig must survive after the source dig drains"
        );
        assert_eq!(saved_world_bytes(&w), saved_world_bytes(&w_mid));
        assert_eq!(w.bits(), w_mid.bits());
        assert_eq!(w.bits(), w_uncapped.bits(), "materialization cap changes when, not what");
    }

    #[test]
    fn queued_support_swap_and_large_backlog_evaluate_projected_support_in_o1_per_cell() {
        use crate::Edit;
        let mut w = World::new(128, 64, 128, 200_000, Box::new(Flat { floor: 2 }));
        let mut bodies = Bodies::new(4, Fx::from_ratio(98, 400));
        // 2-voxel horizontal body at `(10, 10, 10)` and `(11, 10, 10)` initially supported ONLY
        // by foot A `(10, 9, 10)` while foot B `(11, 9, 10)` is empty (`AIR`).
        w.queue_edit(Edit::put(10, 9, 10, 2));
        w.queue_edit(Edit::put(10, 10, 10, 5));
        w.queue_edit(Edit::put(11, 10, 10, 5));
        w.flush();
        assert!(bodies.detach(&mut w, &[(10, 10, 10), (11, 10, 10)]));
        w.flush_transfers();
        bodies.list[0].fresh = false;
        bodies.list[0].resting = true;
        assert!(!bodies.list[0].can_fall(&w));
        assert!(!bodies.list[0].can_fall_after_pending_digs(&w));

        // Queue a support swap: dig foot A `(10, 9, 10)` AND fill empty foot B `(11, 9, 10)` in
        // the same drain. Supported before drain (by A) and supported after drain (by B), so the
        // body is NOT transient!
        w.queue_edit(Edit::dig(10, 9, 10));
        w.queue_edit(Edit::put(11, 9, 10, 2));
        assert!(
            !bodies.list[0].can_fall_after_pending_digs(&w),
            "a queued support swap must not classify a continuously supported resting body as transient"
        );
        w.flush();
        assert!(!bodies.list[0].can_fall(&w));

        // Now test a 64x64 (4,096-support) resting plate with queued digs on all 4,096 supports
        // alongside a 50,000-edit backlog elsewhere: O(1) coordinate indexing must evaluate all
        // 4,096 supports without rescanning the 50,000-edit backlog.
        let mut plate_cells = Vec::with_capacity(4096);
        for z in 20..84u32 {
            for x in 20..84u32 {
                w.queue_edit(Edit::put(x, 20, z, 2));
                w.queue_edit(Edit::put(x, 21, z, 5));
                plate_cells.push((x, 21, z));
            }
        }
        w.flush();
        assert!(bodies.detach(&mut w, &plate_cells));
        w.flush_transfers();
        bodies.list[1].fresh = false;
        bodies.list[1].resting = true;

        // Queue 50,000 unrelated edits across the map plus mismatched `dig_if` on all 4,096 supports.
        for i in 0..50_000u32 {
            let x = 2 + (i % 120);
            let z = 2 + ((i / 120) % 120);
            let y = 30 + ((i / 14_400) % 25);
            w.queue_edit(Edit::dig_if(x, y, z, 9));
        }
        for z in 20..84u32 {
            for x in 20..84u32 {
                w.queue_edit(Edit::dig_if(x, 20, z, 5));
            }
        }
        let started = std::time::Instant::now();
        assert!(!bodies.list[1].can_fall_after_pending_digs(&w));
        for z in 20..84u32 {
            for x in 20..84u32 {
                w.queue_edit(Edit::dig_if(x, 20, z, 2));
            }
        }
        assert!(bodies.list[1].can_fall_after_pending_digs(&w));
        assert!(
            started.elapsed().as_millis() < 200,
            "4,096-support projection took {:?} against a 50k backlog",
            started.elapsed()
        );

        // Also cover a 50,000-edit non-RLE backlog concentrated on ONE single support cell
        // `(11, 9, 10)` (currently `mat = 2` supporting `bodies.list[0]`), verifying constant-time
        // O(1) projection across 4,096 repeated queries and partial tick-capped drains!
        let mut w_single = World::new(64, 32, 64, 256, Box::new(Flat { floor: 2 }));
        let mut b_single = Bodies::new(2, Fx::from_ratio(98, 400));
        w_single.queue_edit(Edit::put(11, 9, 10, 2));
        w_single.queue_edit(Edit::put(11, 10, 10, 5));
        w_single.flush();
        assert!(b_single.detach(&mut w_single, &[(11, 10, 10)]));
        w_single.flush_transfers();
        b_single.list[0].fresh = false;
        b_single.list[0].resting = true;
        let mut distinct_expected = std::collections::BTreeSet::new();
        for i in 0..50_000u32 {
            if i == 300 {
                // Unique transition `90 -> 91` occurring ONLY ONCE (at `i == 300`), which lands
                // inside the retained `FrontSummary` after the first 256-edit capped `flush()`
                // and never appears anywhere in `301..50_000` or `BackSummary`!
                distinct_expected.insert(90);
                w_single.queue_edit(Edit::replace_if(11, 9, 10, 90, 91));
            } else {
                // Use 42,000+ distinct `u16` expected materials (`1000..49000`) to exercise
                // paged `MatTable` and `PagedStack` across >40,000 distinct keys with zero
                // rehashing and zero `Vec` reallocation!
                let exp = if i % 8 == 0 {
                    (3 + (i % 61)) as u16
                } else {
                    (1_000 + (i % 48_000)) as u16
                };
                distinct_expected.insert(exp);
                w_single.queue_edit(Edit::replace_if(11, 9, 10, exp, exp ^ 1));
            }
        }
        assert!(
            distinct_expected.len() >= 42_000,
            "expected >= 42,000 distinct expected materials, got {}",
            distinct_expected.len()
        );
        let single_started = std::time::Instant::now();
        for _ in 0..4_096 {
            assert!(!b_single.list[0].can_fall_after_pending_digs(&w_single));
        }
        // Append a chained conditional transition `2 -> 68 -> AIR` behind the 50,000 edits
        // (`3..=63` are remapped inside the 50,000-edit loop; `2` and `68` are outside `3..=63`).
        w_single.queue_edit(Edit::replace_if(11, 9, 10, 2, 68));
        assert!(!b_single.list[0].can_fall_after_pending_digs(&w_single));
        w_single.queue_edit(Edit::dig_if(11, 9, 10, 68));
        for _ in 0..4_096 {
            assert!(b_single.list[0].can_fall_after_pending_digs(&w_single));
        }
        // Repeatedly insert 4,096 alternating transfers ahead of the 50,002-edit conditional
        // queue backlog: toggling `after_transfers` between `70` (untouched -> `70`), `90`
        // (mapped uniquely at `i == 300` -> `91`), and `2` / `68` (`-> AIR`) must evaluate in
        // worst-case O(1) without replaying the queue!
        for t in 0..2_048 {
            let solid_in = if t % 2 == 0 { 70 } else { 90 };
            let expected_solid = if t % 2 == 0 { 70 } else { 91 };
            w_single.queue_transfer(Edit::put(11, 9, 10, solid_in));
            assert_eq!(w_single.projected_material(11, 9, 10), expected_solid);
            assert!(!b_single.list[0].can_fall_after_pending_digs(&w_single));
            w_single.queue_transfer(Edit::put(11, 9, 10, if t % 2 == 0 { 2 } else { 68 }));
            assert_eq!(w_single.projected_material(11, 9, 10), 0);
            assert!(b_single.list[0].can_fall_after_pending_digs(&w_single));
        }
        // Drain the 4,096 transfers separately first, then reset tick counters (`begin_tick`)
        // and verify a capped `flush()` consumes exactly 256 ordinary edits in worst-case O(1)
        // per edit (with zero hash rehashing or Vec reallocation!).
        w_single.begin_tick();
        let tr_stats = w_single.flush_transfers();
        assert_eq!(tr_stats.examined, 4_096);
        assert_eq!(w_single.queued(), 50_002);

        w_single.begin_tick();
        let cap_started = std::time::Instant::now();
        let fl_stats = w_single.flush();
        assert_eq!(
            fl_stats.examined, 256,
            "capped flush after resetting tick counters must consume 256 ordinary edits"
        );
        assert_eq!(w_single.queued(), 50_002 - 256);
        assert!(
            cap_started.elapsed().as_millis() < 20,
            "capped 256-edit flush took {:?} (must stay O(cap), never O(backlog))",
            cap_started.elapsed()
        );
        assert_eq!(w_single.projected_material(11, 9, 10), 0);
        assert!(b_single.list[0].can_fall_after_pending_digs(&w_single));

        // Before appending `dig_if(91)` to `BackSummary`, `90` still projects to `91` exclusively
        // via edit `i == 300` inside `FrontSummary` (`90 -> 91` appears nowhere in `301..50_002`).
        w_single.queue_transfer(Edit::put(11, 9, 10, 90));
        assert_eq!(w_single.projected_material(11, 9, 10), 91);
        w_single.begin_tick();
        w_single.flush_transfers();

        // Now append `dig_if(91)` (`91 -> 0`) to `BackSummary`: `put(90)` can project to `0`
        // ONLY if `FrontSummary` first maps `90 -> 91` AND `BackSummary` then maps `91 -> 0`!
        w_single.queue_edit(Edit::dig_if(11, 9, 10, 91));
        w_single.queue_edit(Edit::replace_if(11, 9, 10, 71, 0));
        for t in 0..1_024 {
            w_single.queue_transfer(Edit::put(11, 9, 10, 70));
            assert_eq!(w_single.projected_material(11, 9, 10), 70);
            assert!(!b_single.list[0].can_fall_after_pending_digs(&w_single));
            w_single.queue_transfer(Edit::put(11, 9, 10, if t % 2 == 0 { 90 } else { 71 }));
            assert_eq!(w_single.projected_material(11, 9, 10), 0);
            assert!(b_single.list[0].can_fall_after_pending_digs(&w_single));
        }
        assert!(
            single_started.elapsed().as_millis() < 200,
            "projections + 6,144 transfers against 50,003 conditional edits on one cell took {:?}",
            single_started.elapsed()
        );

        // Explicitly cross a `QueueRebuild` completion boundary DURING a 64-edit capped `flush()`
        // drain while `old_front` still holds 4 live 64-edit pages (256 items), force fresh
        // post-swap `queue.eval(...)` projections, and verify bounded <= 2-page reclamation
        // through both the mid-drain swap and final-pop cell pruning (`pop_and_prune`).
        let mut w_rot = World::new(64, 32, 64, 64, Box::new(Flat { floor: 2 }));
        let mut b_rot = Bodies::new(2, Fx::from_ratio(98, 400));
        w_rot.queue_edit(Edit::put(11, 9, 10, 2));
        w_rot.queue_edit(Edit::put(11, 10, 10, 5));
        w_rot.flush();
        assert!(b_rot.detach(&mut w_rot, &[(11, 10, 10)]));
        w_rot.flush_transfers();
        b_rot.list[0].fresh = false;
        b_rot.list[0].resting = true;

        // 1) Push 1,024 conditional edits spanning >140 distinct 256-entry `MatTable` pages:
        //    - After 1,022 pushes: `front` has 511 items (8 leaves, including `95 -> 96` at i=400),
        //      `back` has 511 items (8 leaves, including `96 -> 97` at i=800), `rebuilding = None`.
        //    - Push #1,023 (`i=1022`) makes `back.len() == 512 > front.len() == 511`, starting a
        //      `QueueRebuild` (`512 + 511 = 1,023` steps, `96 -> 97` frozen in `frozen_back_sum`).
        //    - Push #1,024 (`i=1023`) pushes `dig_if(97)` into live `back_sum`.
        for i in 0..1_024u32 {
            if i == 400 {
                w_rot.queue_edit(Edit::replace_if(11, 9, 10, 95, 96));
            } else if i == 800 {
                w_rot.queue_edit(Edit::replace_if(11, 9, 10, 96, 97));
            } else if i == 1_023 {
                w_rot.queue_edit(Edit::dig_if(11, 9, 10, 97));
            } else {
                let exp = (1_000 + i * 37) as u16;
                w_rot.queue_edit(Edit::replace_if(11, 9, 10, exp, exp ^ 1));
            }
        }

        // 2) Drain 3 capped ticks (`3 * 64 = 192` edits). Rebuild is still mid-flight
        //    (`front.len() == 319` [5 leaves], `front_cursor == 70`, `frozen_back_sum` + `back_sum` active).
        for _ in 0..3 {
            w_rot.begin_tick();
            assert_eq!(w_rot.flush().examined, 64);
        }
        assert_eq!(w_rot.queued(), 832);
        // Force fresh three-stage `queue.eval(...)` evaluations pre-swap (`front` -> `frozen` -> `back`):
        w_rot.queue_transfer(Edit::put(11, 9, 10, 70));
        assert_eq!(w_rot.projected_material(11, 9, 10), 70);
        assert!(!b_rot.list[0].can_fall_after_pending_digs(&w_rot));
        w_rot.queue_transfer(Edit::put(11, 9, 10, 95));
        assert_eq!(w_rot.projected_material(11, 9, 10), 0);
        assert!(b_rot.list[0].can_fall_after_pending_digs(&w_rot));
        w_rot.begin_tick();
        assert_eq!(w_rot.flush_transfers().examined, 2);

        // 3) Tick 4's 64-edit capped `flush()` crosses the `QueueRebuild` completion swap on edit
        //    #63 of 64 while `old_front` still holds 256 live items (4 full 64-edit leaves),
        //    retiring `old_front` into `PageTrash` (edit #64 reclaims 2 leaves, leaving 2 leaves
        //    pending in `PageTrash`).
        w_rot.begin_tick();
        let mid_flush = w_rot.flush();
        assert_eq!(mid_flush.examined, 64);
        assert!(
            w_rot.has_pending_retired_pages_for_test(),
            "multi-page retired old_front must remain queued for incremental reclamation after mid-drain swap"
        );
        // Force fresh post-swap `queue.eval(...)` evaluations (changing `after_transfers`: 95 -> 70 -> 95)
        // against the newly swapped `front_sum` (`95 -> 97`) + live `back_sum` (`97 -> 0`):
        w_rot.queue_transfer(Edit::put(11, 9, 10, 70));
        assert_eq!(w_rot.projected_material(11, 9, 10), 70);
        assert!(!b_rot.list[0].can_fall_after_pending_digs(&w_rot));
        w_rot.queue_transfer(Edit::put(11, 9, 10, 95));
        assert_eq!(w_rot.projected_material(11, 9, 10), 0);
        assert!(b_rot.list[0].can_fall_after_pending_digs(&w_rot));
        w_rot.begin_tick();
        assert_eq!(w_rot.flush_transfers().examined, 2);

        // 4) Drain remaining 768 edits across capped ticks down to `queued() == 0`.
        //    Final-pop pruning (`pop_and_prune`) must retire the cell's ~140+ `MatTable` pages
        //    into `PageTrash` rather than synchronously dropping them on the final edit.
        while w_rot.queued() > 0 {
            w_rot.begin_tick();
            let st = w_rot.flush();
            assert!(st.examined > 0 && st.examined <= 64);
        }
        assert_eq!(w_rot.material(11, 9, 10), 0);
        assert!(b_rot.list[0].can_fall(&w_rot));
        assert!(
            w_rot.has_pending_retired_pages_for_test(),
            "final-pop cell pruning must retire paged summary tables into PageTrash instead of synchronous drop"
        );

        // 5) Drain `PageTrash` completely via bounded single-edit operations and verify both
        //    nontrivial page reclamation count and strict `<= 2` pages reclaimed per operation.
        // Quiet ticks only (no new edits at all): `begin_tick` alone keeps reclaiming.
        assert_eq!(w_rot.queued(), 0);
        let mut drain_steps = 0usize;
        while w_rot.has_pending_retired_pages_for_test() {
            w_rot.begin_tick();
            drain_steps += 1;
            assert!(drain_steps < 2_000, "PageTrash failed to drain on idle ticks");
        }
        assert_eq!(w_rot.queued(), 0);
        assert!(
            w_rot.total_pending_reclaimed_pages_for_test() >= 140,
            "expected >= 140 reclaimed stack + summary pages, got {}",
            w_rot.total_pending_reclaimed_pages_for_test()
        );
        assert!(
            w_rot.max_pending_reclaimed_per_op_for_test() <= 2,
            "reclaimed {} pages in a single op (budget is 2)",
            w_rot.max_pending_reclaimed_per_op_for_test()
        );

        // 6) Verify quiet `flush()` ticks WITHOUT `begin_tick()` (matching live `BlastRange::step`)
        //    also drain retired pages completely at the strict `<= 2` page budget.
        let mut w_live = World::new(64, 32, 64, 64, Box::new(Flat { floor: 2 }));
        for i in 0..256u32 {
            let exp = (2_000 + i * 257) as u16;
            w_live.queue_edit(Edit::replace_if(11, 9, 10, exp, exp ^ 1));
        }
        while w_live.queued() > 0 {
            let _ = w_live.flush();
        }
        assert!(
            w_live.has_pending_retired_pages_for_test(),
            "final-pop pruning must leave retired summary pages for quiet flush() draining"
        );
        let mut quiet_flushes = 0usize;
        while w_live.has_pending_retired_pages_for_test() {
            let st = w_live.flush();
            assert_eq!(st.examined, 0);
            quiet_flushes += 1;
            assert!(quiet_flushes < 2_000, "PageTrash failed to drain on quiet flush() ticks");
        }
        assert!(w_live.total_pending_reclaimed_pages_for_test() >= 50);
        assert!(w_live.max_pending_reclaimed_per_op_for_test() <= 2);
    }
}
