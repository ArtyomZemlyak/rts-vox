//! Сетка юнита строится из фактической заполненности вокселей.
//! `unit_to_mesh` выбирает плоские панели со скосами для окрашенных
//! корпусов и узкие фаски для отдельных деталей. В `raster` также
//! собираются импортированные объёмы и оболочки турелей. Ниже описан
//! исходный алгоритм фаски, доступный через `body_to_mesh`.
//!
//! **Почему геометрией, а не шейдером.** ADR-052 решал фаску для
//! рельефа: там миллионы вокселей и инкрементальная пересборка, и
//! лишняя геометрия на каждом ребре разорительна. У тела юнита всё
//! иначе — тысячи вокселей, и меш строится **один раз на тип**,
//! а не на машину. Там, где цена платится единожды, геометрия честнее
//! шейдерного обмана: скругляется силуэт, а не только освещение.
//!
//! Фаски остаются геометрией. Для микрорельефа оболочек VXM2 единственный
//! адаптер armor_ext использует штатное освещение Bevy (см. CLAUDE.md).
//!
//! **Скругляются только настоящие углы.** Ребро получает фаску тогда
//! и только тогда, когда сосед за ним пуст. Внутри плоской стенки
//! соседи есть, фаски нет, грань остаётся ровной — иначе по всей
//! броне пошли бы борозды, а не скругления.
//!
//! **Обход выводится из геометрии, а не назначается.** У фаски
//! двенадцать случаев на воксель, и знак обхода в каждом зависит от
//! того, как легли оси; выписанный руками, он врёт в половине —
//! проверено, 520 отвёрнутых треугольников на танке. Поэтому `quad`
//! смотрит на векторное произведение своих же углов и разворачивает
//! себя сам. Заодно он выбрасывает вырожденные: при нулевой фаске
//! её четырёхугольники схлопываются в отрезок.
//!
//! **Наклонная деталь — повёрнутый том, а не лесенка.** Тело состоит
//! из корневого тома и сегментов (`voxel::unit::Segment`): у каждого
//! свой осевой том, своя точка крепления и свой поворот. Мешер
//! разворачивает каждый том в своей системе координат — корень
//! вокруг середины основания, сегмент вокруг шарнира, — а место
//! в теле задаёт [`segment_frames`], складывая цепочку креплений.
//! Мировая сетка не пиксельная: тело поворачивается целиком на любой
//! угол, и сегмент внутри него — тоже (ADR-231).
//!
//! **Цвет и материал — по отделке воксела**, а не по роли: трак
//! и корпус оба броня, но один резина, другой краска.

/// Material, occupied mini-volume shape and optional owner/finish/part paint.
pub type FragmentMeshKey = (u16, u64, u8, Option<[u8; 3]>);

/// Match the physics shape's cell size. A saturated pile may hold more matter
/// than its bounded shape; that inventory does not enlarge its collision box.
/// Preserved sections already contain world-scale geometry.
pub fn fragment_scale(f: &sim_core::burst::Fragment) -> f32 {
    if f.chunk.is_some() {
        1.0
    } else {
        f.mm as f32 / voxel::unit::WORLD_MM as f32
    }
}

use bevy::prelude::{Component, Quat, Transform, Vec3};
use voxel::unit::{Attach, UnitBody, TURN};

use crate::geom::MeshBuf;

mod paint;
pub use paint::{stock_paint, Paint};

mod towers;
pub use towers::tower_mesh;

pub mod polygon;
pub mod pbr_cut;
pub mod armor_ext;
pub mod vpak;
use pbr_cut::Surface;
mod raster;
mod scars;
pub use scars::finish_damage;
pub use raster::{imported_body_to_mesh, raster_body_to_mesh, segment_micro, FaceOwner, Owners};

#[path = "model/clod.rs"]
pub mod clod;

#[path = "model/rubble.rs"]
mod rubble;
pub use rubble::{
    debris_shard_to_mesh, foliage_tuft_to_mesh, rubble_pile_to_mesh, wood_splinter_to_mesh,
    DEBRIS_SHARD_VARIANTS,
};

/// Шесть направлений: смещение соседа, ось и сторона.
const SIDES: [([i32; 3], usize, bool); 6] = [
    ([1, 0, 0], 0, true),
    ([-1, 0, 0], 0, false),
    ([0, 1, 0], 1, true),
    ([0, -1, 0], 1, false),
    ([0, 0, 1], 2, true),
    ([0, 0, -1], 2, false),
];

/// Насколько ребро съедается фаской, в долях воксела.
///
/// **Половина — это спиленный пополам куб**, и это умолчание. Фаска
/// ест с обеих сторон, поэтому на половине грань схлопывается в точку,
/// а одинокий воксель становится октаэдром. Внутри сплошной брони
/// рёбра не скругляются вовсе — там соседи, — так что плоскости
/// остаются плоскостями, а срезаются только настоящие углы.
///
/// Путь до этого значения стоит помнить. При 0.12 фаска на вокселе
/// в 0.25 м — три сантиметра на шестиметровом танке, и на дистанции
/// боя её нет вовсе. При 0.20 ребро читается вблизи и теряется
/// в бою. Только на половине форма меняется так, что видно
/// с игровой камеры (ADR-206).
pub const BEVEL: f32 = 0.5;

/// A connected debris volume has one cubic outer surface. Internal voxel
/// faces and seams do not become geometry.
pub fn fragment_to_mesh(shape: u64, side: u8, colour: [f32; 4]) -> MeshBuf {
    // A half-cell bevel turns a single debris voxel into an octahedron. Keep
    // debris cubic, with fewer triangles and the same physical bounds.
    const FRAGMENT_BEVEL: f32 = 0.0;
    let side = i32::from(side.clamp(1, 4));
    let solid = |p: [i32; 3]| {
        p.iter().all(|&v| v >= 0 && v < side)
            && shape & (1 << (p[0] + side * p[1] + side * side * p[2])) != 0
    };
    let centre = sim_core::burst::shape_centre(shape, side as u8);
    let centre = [centre.x, centre.y, centre.z].map(|v| v.to_f64_lossy() as f32);
    let cells: Vec<[i32; 3]> = (0..side.pow(3))
        .filter(|&i| shape & (1 << i) != 0)
        .map(|i| [i % side, i / side % side, i / (side * side)])
        .collect();
    let lo: [f32; 3] = std::array::from_fn(|a| cells.iter().map(|p| p[a]).min().unwrap() as f32);
    let hi: [f32; 3] =
        std::array::from_fn(|a| cells.iter().map(|p| p[a]).max().unwrap() as f32 + 1.0);
    let mut out = MeshBuf::default();
    let span: [f32; 3] = std::array::from_fn(|a| hi[a] - lo[a]);
    if cells.len() == span.iter().product::<f32>() as usize {
        // Most consolidated piles are solid boxes. Mesh their six surfaces
        // directly, rather than tessellating every voxel of the same plane.
        let put = |p: [f32; 3]| {
            std::array::from_fn(|a| lo[a] + 0.01 + p[a] * (span[a] - 0.02) - 0.5 - centre[a])
        };
        let bevel = FRAGMENT_BEVEL;
        for (_, axis, positive) in SIDES {
            face(axis, positive, bevel, colour, None, &|_, _| true, &put, &mut out);
        }
        corners(bevel, colour, &|_, _| true, &put, &mut out);
        return out;
    }
    let mid: [f32; 3] = std::array::from_fn(|a| (lo[a] + hi[a]) * 0.5);
    let shrink: [f32; 3] = std::array::from_fn(|a| (span[a] - 0.02) / span[a]);
    let offset: [f32; 3] = std::array::from_fn(|a| mid[a] - 0.5 - centre[a]);
    for at in cells {
        let put = |p: [f32; 3]| {
            std::array::from_fn(|a| {
                // One shrink of the whole connected volume matches the physical
                // .49-cell outer margin without opening cracks between voxels.
                (at[a] as f32 + p[a] - mid[a]) * shrink[a] + offset[a]
            })
        };
        let free = |a: usize, sign: i32| {
            let mut p = at;
            p[a] += sign;
            !solid(p)
        };
        for (d, axis, positive) in SIDES {
            if !solid(std::array::from_fn(|a| at[a] + d[a])) {
                face(
                    axis,
                    positive,
                    FRAGMENT_BEVEL,
                    colour,
                    None,
                    &free,
                    &put,
                    &mut out,
                );
            }
        }
        corners(FRAGMENT_BEVEL, colour, &free, &put, &mut out);
    }
    out
}

#[cfg(test)]
#[path = "model/integrity_tests.rs"]
mod integrity_tests;

/// Развернуть тело в треугольники со скруглёнными рёбрами.
///
/// `layers` — какие слои по высоте брать, полуоткрыто: башню и корпус
/// надо рисовать порознь, они вращаются в разные стороны.
/// Соседи за пределами этих слоёв не скрывают грани: каждая движущаяся
/// часть замкнута самостоятельно, включая палубу и днище башни.
/// `centre` — точка тома в вокселях, которая встаёт в начало
/// координат меша: у корня это [`root_centre`], у сегмента —
/// шарнир ([`pivot_centre`]), потому что вокруг него сегмент
/// и поворачивается.
/// Треугольники раскладываются **по отделкам**, а не в один буфер:
/// сталь, стекло и резина отвечают на свет по-разному, и ответ этот
/// задаётся материалом, а вершина его нести не может (ADR-211).
/// Буферов ровно [`crate::look::FINISHES`]; пустые вызывающий
/// пропускает.
pub fn body_to_mesh(
    b: &UnitBody,
    tint: [f32; 3],
    scale: f32,
    layers: (usize, usize),
    bevel: f32,
    centre: [f32; 3],
    outs: &mut [MeshBuf; crate::look::FINISHES],
) {
    painted_body_to_mesh(b, tint, scale, layers, bevel, centre, outs, None);
}

#[allow(clippy::too_many_arguments)]
pub fn painted_body_to_mesh(
    b: &UnitBody,
    tint: [f32; 3],
    scale: f32,
    layers: (usize, usize),
    bevel: f32,
    centre: [f32; 3],
    outs: &mut [MeshBuf; crate::look::FINISHES],
    paint: Option<Paint>,
) {
    body_to_mesh_region(
        b,
        tint,
        scale,
        layers,
        bevel,
        centre,
        outs,
        (
            [0; 3],
            [b.vol.nx as usize, b.vol.ny as usize, b.vol.nz as usize],
        ),
        paint,
        |x, y, z| b.vol.get(x, y, z),
        None,
    );
}

/// Preserve small fittings with a narrow edge cut. A damage event must
/// never change the silhouette of every other cell on the model.
pub const EDGE_CUT: f32 = 0.125;

pub fn unit_to_mesh(
    body: &UnitBody,
    tint: [f32; 3],
    layers: (usize, usize),
    centre: [f32; 3],
    outs: &mut [MeshBuf; crate::look::FINISHES],
    paint: Option<Paint>,
    dent: impl Fn([u8; 3]) -> f32,
) -> Option<Owners> {
    let size = [body.vol.nx, body.vol.ny, body.vol.nz].map(usize::from);
    let bounds = (
        [0, layers.0.min(layers.1).min(size[1]), 0],
        [size[0], layers.1.min(size[1]), size[2]],
    );
    unit_region(
        body,
        tint,
        1.,
        centre,
        outs,
        bounds,
        paint,
        |x, y, z| body.vol.get(x, y, z),
        dent,
        None,
    )
}

/// Draw a damaged moving part in its own voxel coordinates.
pub fn segment_to_mesh(
    body: &UnitBody,
    original: &UnitBody,
    tint: [f32; 3],
    pivot: [f32; 3],
    outs: &mut [MeshBuf; crate::look::FINISHES],
    paint: Option<Paint>,
    dent: impl Fn([u8; 3]) -> f32,
) {
    let size = [body.vol.nx, body.vol.ny, body.vol.nz].map(usize::from);
    body_to_mesh_region(
        body, tint, 1., (0, size[1]), EDGE_CUT, pivot, outs,
        ([0; 3], size), paint, |x, y, z| body.vol.get(x, y, z),
        Some(scars::Damage { original, dent: &dent }),
    );
}

#[allow(clippy::too_many_arguments)]
fn unit_region(
    body: &UnitBody,
    tint: [f32; 3],
    scale: f32,
    centre: [f32; 3],
    outs: &mut [MeshBuf; crate::look::FINISHES],
    region: ([usize; 3], [usize; 3]),
    paint: Option<Paint>,
    occupied: impl Fn(usize, usize, usize) -> bool,
    dent: impl Fn([u8; 3]) -> f32,
    original: Option<&UnitBody>,
) -> Option<Owners> {
    if body.has_cuts() || paint.is_some_and(|p| p.root()) {
        Some(raster::panel_mesh(
            body, tint, centre, scale, outs, paint, region, &occupied, dent, original,
        ))
    } else {
        body_to_mesh_region(
            body,
            tint,
            scale,
            (0, body.vol.ny as usize),
            EDGE_CUT,
            centre,
            outs,
            region,
            paint,
            occupied,
            original.map(|original| scars::Damage { original, dent: &dent }),
        );
        None
    }
}

/// Small surface excerpt for a presentation-only voxel inspector. Two cells
/// of padding keep the clipping box away from artificial region boundaries.
pub fn inspection_cell_mesh(b: &UnitBody, cell: [usize; 3]) -> Vec<MeshBuf> {
    let mut buffers = std::array::from_fn(|_| MeshBuf::default());
    let lo = cell.map(|v| v.saturating_sub(2));
    let hi = cell.map(|v| v.saturating_add(3));
    body_to_mesh_region(
        b,
        [1.0; 3],
        1.0,
        (0, usize::MAX),
        EDGE_CUT,
        [0.0; 3],
        &mut buffers,
        (lo, hi),
        None,
        |x, y, z| b.vol.get(x, y, z),
        None,
    );
    buffers.into_iter().filter(|b| !b.is_empty()).collect()
}

#[allow(clippy::too_many_arguments)]
fn body_to_mesh_region(
    b: &UnitBody,
    tint: [f32; 3],
    scale: f32,
    layers: (usize, usize),
    bevel: f32,
    centre: [f32; 3],
    outs: &mut [MeshBuf; crate::look::FINISHES],
    region: ([usize; 3], [usize; 3]),
    paint: Option<Paint>,
    occupied: impl Fn(usize, usize, usize) -> bool,
    damage: Option<scars::Damage<'_>>,
) {
    let palette = paint.map(|_| {
        crate::look::FINISH_ALL.map(|f| crate::look::to_linear(crate::look::finish_srgb(f, tint)))
    });
    let starts = outs.each_ref().map(|buf| buf.pos.len());
    let (nx, ny, nz) = (b.vol.nx as usize, b.vol.ny as usize, b.vol.nz as usize);
    // Plain renderers (including inspection and attached wreck parts) also
    // need the exact cell planes, regardless of whether there is a paint map.
    if b.has_cuts() {
        let mut lo = region.0;
        let mut hi = region.1;
        hi = [hi[0].min(nx), hi[1].min(ny).min(layers.1), hi[2].min(nz)];
        lo[1] = lo[1].max(layers.0);
        if (0..3).any(|axis| lo[axis] >= hi[axis]) {
            return;
        }
        let dent = |cell| damage.as_ref().map_or(0., |d| (d.dent)(cell));
        raster::panel_mesh(
            b, tint, centre, scale, outs, paint, (lo, hi), &occupied, dent,
            damage.as_ref().map(|d| d.original),
        );
        return;
    }
    let bevel = bevel.clamp(0.0, 0.5);
    let half = centre;
    let lo = [region.0[0], layers.0.max(region.0[1]), region.0[2]];
    let hi = [
        region.1[0].min(nx),
        layers.1.min(ny).min(region.1[1]),
        region.1[2].min(nz),
    ];
    let solid = |p: [i32; 3]| -> bool {
        p[0] >= lo[0] as i32
            && p[0] < hi[0] as i32
            && p[1] >= lo[1] as i32
            && p[1] < hi[1] as i32
            && p[2] >= lo[2] as i32
            && p[2] < hi[2] as i32
            && occupied(p[0] as usize, p[1] as usize, p[2] as usize)
    };

    for z in lo[2]..hi[2] {
        for y in lo[1]..hi[1] {
            for x in lo[0]..hi[0] {
                if !occupied(x, y, z) {
                    continue;
                }
                // Отделка воксела решает и цвет, и буфер: код тела,
                // а без него — роль (ADR-231).
                let surface = b.surface_at(x, y, z);
                let f = crate::look::finish_of(surface & !voxel::unit::RAISED_TOP, b.part_at(x, y, z));
                let c = crate::look::to_linear(crate::look::finish_srgb(f, tint));
                let out = &mut outs[f as usize];
                let first = out.pos.len();
                let at = [x as i32, y as i32, z as i32];
                // Местная точка воксела → мировая.
                let put = |p: [f32; 3]| -> [f32; 3] {
                    [
                        (at[0] as f32 + p[0] - half[0]) * scale,
                        (at[1] as f32 + p[1] - half[1]) * scale,
                        (at[2] as f32 + p[2] - half[2]) * scale,
                    ]
                };
                let free = |k: usize, s: i32| -> bool {
                    let mut p = at;
                    p[k] += s;
                    !solid(p)
                };
                let depth = damage.as_ref().map_or(0., |damage| (damage.dent)(at.map(|i| i as u8)));
                for (d, axis, positive) in SIDES {
                    let neighbour = [at[0] + d[0], at[1] + d[1], at[2] + d[2]];
                    if solid(neighbour) {
                        continue;
                    }
                    let side = axis * 2 + usize::from(!positive);
                    let tile = paint
                        .zip(palette.as_ref())
                        .and_then(|(p, colours)| p.tile(at, side, colours));
                    let face_start = out.pos.len();
                    face(axis, positive, bevel, c, tile, &free, &put, out);
                    if damage.as_ref().is_some_and(|d| d.was_solid(y as u8, neighbour)) {
                        out.scars.push((face_start..out.pos.len(), 0.));
                    }
                }
                corners(bevel, c, &free, &put, out);
                if depth > 0. && first < out.pos.len() {
                    out.scars.push((first..out.pos.len(), depth.min(1.)));
                }
                if surface & voxel::unit::RAISED_TOP != 0 && free(1, 1) && first < out.pos.len() {
                    // Only shared corners inside an intact patch rise. Its perimeter
                    // stays flush, including edges newly exposed by damage.
                    let capped = |dx: i32, dz: i32| {
                        let p = [at[0] + dx, at[1], at[2] + dz];
                        solid(p) && !solid([p[0], p[1] + 1, p[2]])
                            && b.surface_at(p[0] as usize, y, p[2] as usize)
                                & voxel::unit::RAISED_TOP != 0
                    };
                    let heights = [[-1, -1], [1, -1], [-1, 1], [1, 1]].map(|[dx, dz]| {
                        if capped(dx, 0) && capped(0, dz) && capped(dx, dz) { 0.4 } else { 0.0 }
                    });
                    if heights != [0.0; 4] {
                        let origin = put([0.0; 3]);
                        for p in &mut out.pos[first..] {
                            let u = (p[0] - origin[0]) / scale;
                            let v = (p[2] - origin[2]) / scale;
                            let near = heights[0] + (heights[1] - heights[0]) * u;
                            let far = heights[2] + (heights[3] - heights[2]) * u;
                            p[1] += (p[1] - origin[1]) * (near + (far - near) * v);
                        }
                        update_shaped_normals(out, first);
                    }
                }
            }
        }
    }
    if damage.is_some() {
        scars::deform(outs, starts, scale);
    }
    for (buf, start) in outs.iter_mut().zip(starts) {
        if b.piston_rod {
            shape_piston_rod(buf, start, b, scale, centre);
        }
        crate::unit_surface::map(buf, start, b.mm as f32 / (1000.0 * scale));
    }
}

/// Taper the sliding rod between its two end fittings. Work in template
/// coordinates so damage excerpts and detached pieces retain the same profile.
fn shape_piston_rod(buf: &mut MeshBuf, start: usize, b: &UnitBody, scale: f32, centre: [f32; 3]) {
    let length = f32::from(b.vol.nx);
    let size = [length, f32::from(b.vol.ny), f32::from(b.vol.nz)];
    for p in &mut buf.pos[start..] {
        let x = p[0] / scale + centre[0];
        let from_end = x.min(length - x) / length;
        let taper = ((from_end - 0.1875) * 16.0).clamp(0.0, 1.0);
        // Each exterior cell keeps its centre inside the drawn cross-section.
        let inset = taper * 0.45;
        for a in [1, 2] {
            let mid = (0.5 * size[a] - centre[a]) * scale;
            p[a] -= (p[a] - mid) * (2.0 * inset / size[a]);
        }
    }
    update_shaped_normals(buf, start);
}

// tri() emits three distinct vertices per triangle. Preserve its original
// outward orientation after shaping a surface.
fn update_shaped_normals(buf: &mut MeshBuf, start: usize) {
    for (points, normals) in buf.pos[start..]
        .chunks_exact(3)
        .zip(buf.nrm[start..].chunks_exact_mut(3))
    {
        let a = Vec3::from(points[0]);
        let n = (Vec3::from(points[1]) - a)
            .cross(Vec3::from(points[2]) - a)
            .normalize_or_zero();
        let outward = Vec3::from(normals[0]);
        if n.length_squared() > 0.0 {
            normals.fill((if n.dot(outward) < 0.0 { -n } else { n }).to_array());
        }
    }
}

/// Original finish and silhouette of a detached section, relative to its mass
/// centre. The captured hull/turret frames stop following the parent machine.
pub fn section_to_mesh(
    template: &UnitBody,
    chunk: &sim_core::burst::chunk::Chunk,
) -> Vec<(usize, MeshBuf)> {
    section_to_mesh_tinted(
        template,
        chunk,
        crate::look::side_tint()[chunk.owner as usize % 2],
    )
}

pub fn section_to_mesh_tinted(
    template: &UnitBody,
    chunk: &sim_core::burst::chunk::Chunk,
    tint: [f32; 3],
) -> Vec<(usize, MeshBuf)> {
    section_with_art(template, chunk, tint, SectionArt::Plain)
}

/// Keep artwork out of the physical chunk and snapshot. Resolve it from the
/// original scenario, just like a damaged body still attached to its unit.
#[derive(Clone, Copy)]
pub enum SectionArt<'a> {
    Plain,
    Stock(modding::range::RangeUnitKind),
    Equipped(modding::range::RangeUnitKind),
    Raster(&'a str),
}

pub fn section_with_art(
    template: &UnitBody,
    chunk: &sim_core::burst::chunk::Chunk,
    tint: [f32; 3],
    art: SectionArt<'_>,
) -> Vec<(usize, MeshBuf)> {
    section_to_mesh_impl::<true, false>(template, chunk, tint, art, None)
        .into_iter().map(|(surface,buf)| {
            let Surface::Finish(k)=surface else { unreachable!("no model requested") };
            (k,buf)
        }).collect()
}

pub fn range_section(
    template: &UnitBody,
    chunk: &sim_core::burst::chunk::Chunk,
    tint: [f32; 3],
    art: SectionArt<'_>,
    config: &modding::explosion::ExplosionConfig,
) -> Vec<(usize, MeshBuf)> {
    section_to_mesh_impl::<true, false>(template, chunk, tint, art, Some((config, None)))
        .into_iter().map(|(surface,buf)| {
            let Surface::Finish(k)=surface else { unreachable!("no model requested") };
            (k,buf)
        }).collect()
}

#[derive(Clone, Copy)]
pub struct SectionModel<'a> {
    pub pack: &'a polygon::Pack,
    pub view: polygon::View,
    /// The caller applies soot and the fracture pass after the local transform.
    pub charred: bool,
}

pub fn range_section_geometry(
    template: &UnitBody,
    chunk: &sim_core::burst::chunk::Chunk,
    tint: [f32; 3],
    art: SectionArt<'_>,
    config: &modding::explosion::ExplosionConfig,
    model: Option<SectionModel<'_>>,
) -> Vec<(Surface, MeshBuf)> {
    section_to_mesh_impl::<true, true>(template, chunk, tint, art, Some((config, model)))
}

/// A surface can be empty when an interior owner separates. It must not
/// reveal the old collision hull just because it had no exterior decoration.
#[allow(clippy::too_many_arguments)]
fn section_surface(
    art: SectionArt<'_>,
    source: &UnitBody,
    chunk: &sim_core::burst::chunk::Chunk,
    layer: usize,
    centre: [f32; 3],
    tint: [f32; 3],
    buffers: &mut [MeshBuf; crate::look::FINISHES],
    dent: impl Fn([u8; 3]) -> f32,
) -> (bool, Option<Owners>) {
    let dims = [source.vol.nx, source.vol.ny, source.vol.nz];
    let cells = chunk
        .cells
        .iter()
        .copied()
        .filter(|c| usize::from(source.turret_y > 0 && c[1] >= source.turret_y) == layer);
    let owners = match art {
        SectionArt::Plain => return (false, None),
        SectionArt::Stock(kind) | SectionArt::Equipped(kind) if chunk.body.is_some() => {
            let Some(owners) = tower_mesh(kind, source, layer == 1, tint, buffers, dent) else {
                return (false, None);
            };
            let shift = Vec3::from(root_centre(source)) - Vec3::from(centre);
            for p in buffers.iter_mut().flat_map(|b| &mut b.pos) {
                *p = (Vec3::from(*p) + shift).to_array();
            }
            Some(owners)
        }
        SectionArt::Stock(kind) | SectionArt::Equipped(kind) => {
            let Some(tiles) = towers::tiles(kind, source) else {
                return (false, None);
            };
            let visible: Vec<_> = cells
                .filter(|c| (0..3).all(|a| c[a] < dims[a]))
                .map(|p| {
                    let [x, y, z] = p.map(usize::from);
                    (p, source.part_at(x, y, z), source.finish_at(x, y, z))
                })
                .collect();
            Some(raster::detached_mesh(
                source, &visible, tint, centre, buffers, tiles, |p| p, dent,
            ))
        }
        SectionArt::Raster(tiles) if chunk.body.is_some() => {
            // Imported rasters have one rigid root frame.
            if layer == 0 {
                Some(imported_body_to_mesh(
                    source, tint, centre, buffers, tiles, dent,
                ))
            } else {
                None
            }
        }
        SectionArt::Raster(tiles) => {
            let visible: Vec<_> = cells
                .filter(|c| (0..3).all(|a| c[a] < dims[a]))
                .map(|p| {
                    let [x, y, z] = p.map(usize::from);
                    (p, source.part_at(x, y, z), source.finish_at(x, y, z))
                })
                .collect();
            Some(raster::detached_mesh(
                source, &visible, tint, centre, buffers, tiles, |p| p, dent,
            ))
        }
    };
    (true, owners)
}

/// Local frames frozen at separation, shared by surfaces and their physics overlays.
pub fn section_frames(chunk: &sim_core::burst::chunk::Chunk) -> [(bevy::math::Mat3, Vec3); 2] {
    let v = |p: sim_core::damage::V3| {
        Vec3::from_array([p.x, p.y, p.z].map(|n| n.raw() as f32 / fx::ONE_RAW as f32))
    };
    chunk.frames.map(|frame| {
        let basis = bevy::math::Mat3::from_cols(v(frame.x), v(frame.y), v(frame.z));
        (basis, v(frame.base.sub(chunk.centre)))
    })
}

/// Share the same attachment visibility rule with inspection outlines.
pub fn attached_section_frames<'a>(
    template: &'a UnitBody,
    source: &'a UnitBody,
) -> impl Iterator<Item = (usize, SegFrame)> + 'a {
    segment_frames(source, 1.0 / voxel::unit::WORLD_MM as f32)
        .into_iter()
        .enumerate()
        .filter(move |(_, sg)| {
            let at = (sg.pos * (voxel::unit::WORLD_MM as f32 / source.mm as f32)
                + Vec3::from(root_centre(source)))
            .floor()
            .as_ivec3();
            let [x, y, z] = at.to_array().map(|v| v as usize);
            let v = &source.vol;
            x >= v.nx as usize || y >= v.ny as usize || z >= v.nz as usize
                || !template.vol.get(x, y, z) || v.get(x, y, z)
        })
}

fn section_to_mesh_impl<const BOUNDED: bool, const PBR: bool>(
    template: &UnitBody,
    chunk: &sim_core::burst::chunk::Chunk,
    tint: [f32; 3],
    art: SectionArt<'_>,
    range: Option<(&modding::explosion::ExplosionConfig, Option<SectionModel<'_>>)>,
) -> Vec<(Surface, MeshBuf)> {
    // A preserved wreck can outlive a refit of its owner. Attaching the
    // replacement pack to a different grid can index beyond the wreck.
    let template = chunk
        .segment
        .map_or(template, |i| &template.segments[usize::from(i)].body);
    let dims = |body: &UnitBody| (body.vol.nx, body.vol.ny, body.vol.nz, body.mm);
    let replacement = chunk.body.as_deref().filter(|body| dims(body) != dims(template));
    let template = replacement.unwrap_or(template);
    let art = if replacement.is_some() { SectionArt::Plain } else { art };
    let model = range.and_then(|(_, pack)| pack).filter(|_| replacement.is_none());
    let config = range.map(|(config, _)| config);
    let stock = match art {
        SectionArt::Stock(kind) | SectionArt::Equipped(kind) => Some(kind),
        _ => None,
    };
    let paint = stock.and_then(|kind| stock_paint(kind, chunk.segment.map(usize::from)));
    let mut out = Vec::new();
    let corpse = chunk.body.as_deref();
    let source = corpse.unwrap_or(template);
    let rolling = match art {
        SectionArt::Equipped(kind) if PBR && model.is_none() && chunk.segment.is_none()
            && kind.rail_car() && polygon::series::rolling::original(kind, source).is_some() => Some(kind),
        _ => None,
    };
    let mut removed = std::collections::BTreeSet::new();
    if corpse.is_some() && model.is_none() && rolling.is_none() {
        for z in 0..source.vol.nz {
            for y in 0..source.vol.ny {
                for x in 0..source.vol.nx {
                    if template.vol.get(x as usize, y as usize, z as usize)
                        && !source.vol.get(x as usize, y as usize, z as usize)
                    {
                        removed.insert([x, y, z]);
                    }
                }
            }
        }
    }
    let frame_parts = section_frames(chunk);
    let transform = |buf: &mut MeshBuf, basis: bevy::math::Mat3, offset: Vec3| {
        for p in &mut buf.pos {
            *p = (basis * Vec3::from_array(*p) + offset).to_array();
        }
        for n in &mut buf.nrm {
            *n = (basis * Vec3::from_array(*n)).to_array();
        }
        for t in &mut buf.tan {
            let v = basis * Vec3::new(t[0], t[1], t[2]);
            t[0] = v.x;
            t[1] = v.y;
            t[2] = v.z;
        }
    };
    for (layer, &(basis, offset)) in frame_parts.iter().enumerate() {
        // The rotating layer has its own frozen frame even on a full GLB.
        if layer != 0 && model.is_some() && template.turret_y == 0 { continue; }
        // Only skip empty iteration space. Neighbour occupancy, original
        // coordinates, surface mapping and vertex emission order stay exact.
        let region = if BOUNDED && corpse.is_none() {
            let mut lo = [usize::MAX; 3];
            let mut hi = [0; 3];
            for c in &chunk.cells {
                if usize::from(template.turret_y > 0 && c[1] >= template.turret_y) != layer {
                    continue;
                }
                for a in 0..3 {
                    lo[a] = lo[a].min(usize::from(c[a]));
                    hi[a] = hi[a].max(usize::from(c[a]) + 1);
                }
            }
            if lo[0] == usize::MAX {
                continue;
            }
            (lo, hi)
        } else {
            (
                [0; 3],
                [
                    source.vol.nx as usize,
                    source.vol.ny as usize,
                    source.vol.nz as usize,
                ],
            )
        };
        let mut buffers: [MeshBuf; crate::look::FINISHES] =
            std::array::from_fn(|_| MeshBuf::default());
        let centre = chunk.frames[layer]
            .centre
            .map(|v| v.raw() as f32 / fx::ONE_RAW as f32);
        let scale = source.mm as f32 / voxel::unit::WORLD_MM as f32;
        let dent = |cell: [u8; 3]| {
            let Some(&work) = chunk.dents.get(&cell) else { return 0. };
            let at = cell.map(usize::from);
            if let Some(config) = config {
                let cost = sim_core::blast::unit_work(source, at, config).max(1);
                (work as f32 / cost as f32).min(1.)
            } else if source.part_at(at[0], at[1], at[2]) != voxel::Part::Core {
                0.08 / raster::DENT_DEPTH
            } else {
                0.
            }
        };
        // The caller has already rebased imported face samples onto the segment.
        // Stock tower artwork, in contrast, is valid only on the root.
        let (surfaced, mut owners) = if model.is_some() || rolling.is_some() {
            (true, None)
        } else if chunk.segment.is_none() || matches!(art, SectionArt::Raster(_)) {
            section_surface(art, source, chunk, layer, centre, tint, &mut buffers, dent)
        } else {
            (false, None)
        };
        // Wrecks already own a full occupancy volume.
        let raster_part = model.is_none() && surfaced && chunk.segment.is_some();
        let selected_cells = (corpse.is_none() && (model.is_some() || raster_part || matches!(art, SectionArt::Equipped(_)) || (BOUNDED && !surfaced))).then(|| {
            let dims: [u8; 3] =
                std::array::from_fn(|a| u8::try_from(region.1[a] - region.0[a]).unwrap());
            let mut mask = voxel::topo::unit::UnitVol::new(dims[0], dims[1], dims[2]);
            for c in &chunk.cells {
                if usize::from(template.turret_y > 0 && c[1] >= template.turret_y) == layer {
                    let p = c.map(usize::from);
                    mask.set(
                        p[0] - region.0[0],
                        p[1] - region.0[1],
                        p[2] - region.0[2],
                        true,
                    );
                }
            }
            mask
        });
        let present = |cell: [u8; 3]| {
                if usize::from(template.turret_y > 0 && cell[1] >= template.turret_y) != layer {
                    return false;
                }
                let p = cell.map(usize::from);
                if let Some(mask) = selected_cells.as_ref() {
                    (0..3).all(|a| (region.0[a]..region.1[a]).contains(&p[a]))
                        && mask.get(p[0] - region.0[0], p[1] - region.0[1], p[2] - region.0[2])
                } else {
                    source.vol.get(p[0], p[1], p[2])
                }
        };
        if let Some(kind) = rolling {
            use polygon::series::rolling::{pieces, State};
            let state = if corpse.is_some() { State::Damaged } else { State::Chip(&chunk.cells) };
            for mut piece in pieces(kind, source, centre, tint, state, present, dent)
                .expect("registered rail frame")
            {
                // RSH1 already uses world units. Freeze running gear into the
                // original frame so both halves of a split share the same cut.
                transform(&mut piece.buf, basis, offset);
                out.push((piece.surface, piece.buf));
            }
            return out;
        }
        if let Some(model) = model {
            if model.pack.is_pbr() && model.view != polygon::View::Cells {
                for (surface, mut buf) in model.pack.pbr_surfaces(
                    chunk.segment.map(usize::from), centre, tint, present, dent,
                    corpse.is_none().then_some(chunk.cells.as_slice()),
                ) {
                    for p in &mut buf.pos { *p = p.map(|v| v * scale); }
                    transform(&mut buf, basis, offset);
                    out.push((surface, buf));
                }
            } else {
                model.pack.draw_selected(
                    chunk.segment.map(usize::from), centre, tint, &mut buffers, present, dent, model.view,
                    corpse.is_none().then_some(chunk.cells.as_slice()),
                );
            }
        }
        // A detached segment has no corpse removal journal. Only mark an
        // exposed neighbour that was occupied in this part's own template.
        // Clipped faces next to still-present half cells are not fractures.
        if raster_part {
            if let (Some(faces), Some(mask)) = (&owners, &selected_cells) {
                for neighbour in faces.iter().flatten().filter_map(|face| face.neighbour()) {
                    let [x, y, z] = neighbour.map(usize::from);
                    let v = &source.vol;
                    if x >= v.nx as usize || y >= v.ny as usize || z >= v.nz as usize
                        || !v.get(x, y, z)
                    {
                        continue;
                    }
                    if !(0..3).all(|a| (region.0[a]..region.1[a]).contains(&usize::from(neighbour[a])))
                        || !mask.get(x - region.0[0], y - region.0[1], z - region.0[2])
                    {
                        removed.insert(neighbour);
                    }
                }
            }
        }
        if surfaced {
            for p in buffers.iter_mut().flat_map(|b| &mut b.pos) {
                *p = p.map(|v| v * scale);
            }
        } else if BOUNDED && corpse.is_none() {
            // A panel needs only its own occupancy; keep source coordinates
            // for finish/role/surface mapping without cloning the whole unit.
            let mask = selected_cells.as_ref().unwrap();
            let selected = |x, y, z| mask.get(x - region.0[0], y - region.0[1], z - region.0[2]);
            owners = unit_region(
                source,
                tint,
                scale,
                centre,
                &mut buffers,
                region,
                paint,
                selected,
                dent,
                chunk.segment.map(|_| template),
            );
        } else {
            let mut part = source.clone();
            if corpse.is_some() {
                for (i, col) in part.vol.cols.iter_mut().enumerate() {
                    let y = (i / part.vol.words as usize) % part.vol.ny as usize;
                    if usize::from(part.turret_y > 0 && y >= part.turret_y as usize) != layer {
                        *col = 0;
                    }
                }
            } else {
                part.vol.cols.fill(0);
                for c in &chunk.cells {
                    if usize::from(template.turret_y > 0 && c[1] >= template.turret_y) == layer {
                        part.vol
                            .set(c[0] as usize, c[1] as usize, c[2] as usize, true);
                    }
                }
            }
            owners = unit_region(
                &part,
                tint,
                scale,
                centre,
                &mut buffers,
                region,
                paint,
                |x, y, z| part.vol.get(x, y, z),
                dent,
                chunk.segment.map(|_| template),
            );
        }
        // The surface's logical owners are separate from the hull's quad
        // array. Apply their damage before joining the per-finish batches.
        let mut equipment: [MeshBuf; crate::look::FINISHES] = std::array::from_fn(|_| MeshBuf::default());
        if let SectionArt::Equipped(kind) = art {
            // Detached base vertices already include the body scale. The
            // separately generated equipment still uses native cell units.
            if model.is_none() && chunk.segment.is_none() && layer == 0 && kind.rail_car() {
                polygon::series::seat_rail_treads(kind, source, centre, scale, &mut buffers);
            }
            polygon::series::draw(kind, source, chunk.segment.map(usize::from), layer == 1,
                centre, tint, &mut equipment, present, dent,
                corpse.is_none().then_some(chunk.cells.as_slice()));
        }
        for (finish, (mut buf, mut extra)) in buffers.into_iter().zip(equipment).enumerate() {
            if !extra.is_empty() {
                weather(&mut extra, finish);
                finish_damage(&mut extra, false);
                for p in &mut extra.pos { *p = p.map(|x| x * scale); }
            }
            if buf.is_empty() && extra.is_empty() {
                continue;
            }
            if !model.is_some_and(|m| m.charred) {
                weather(&mut buf, finish);
                finish_damage(&mut buf, false);
            }
            if model.is_none() && (chunk.segment.is_none() || surfaced) && !(chunk.dents.is_empty() && removed.is_empty()) {
                if let Some(ref faces) = owners {
                    owned_damage_marks(&mut buf, &faces[finish], source, &chunk.dents, &removed);
                } else {
                    damage_marks(&mut buf, source, &chunk.dents, &removed, scale, centre);
                }
            }
            if !extra.is_empty() {
                let base = buf.pos.len() as u32;
                buf.idx.extend(extra.idx.into_iter().map(|i| i + base));
                buf.pos.extend(extra.pos);
                buf.nrm.extend(extra.nrm);
                buf.col.extend(extra.col);
                buf.uv.extend(extra.uv);
                buf.tan.extend(extra.tan);
            }
            transform(&mut buf, basis, offset);
            out.push((Surface::Finish(finish), buf));
        }
    }
    // Static attached volumes keep the original model silhouette. Articulated
    // locomotion poses are not authoritative yet; these use attachment frames.
    if corpse.is_some() {
        for (i, sg) in attached_section_frames(template, source) {
            let segment = &source.segments[i];
            let mut buffers: [MeshBuf; crate::look::FINISHES] =
                std::array::from_fn(|_| MeshBuf::default());
            let scale = segment.body.mm as f32 / voxel::unit::WORLD_MM as f32;
            let (parent, offset) = frame_parts[usize::from(sg.turret)];
            let basis = parent * bevy::math::Mat3::from_quat(sg.rot);
            let offset = offset + parent * sg.pos;
            if let Some(model) = model {
                // A whole-body snapshot can still own attached parts. Never
                // synthesize a block surface over a separated wheel's holes.
                let v = &segment.body.vol;
                if model.pack.is_pbr() && model.view != polygon::View::Cells {
                    for (surface, mut buf) in model.pack.pbr_surfaces(
                        Some(i), pivot_centre(&segment.attach), tint,
                        |[x, y, z]| v.get(x.into(), y.into(), z.into()), |_| 0., None,
                    ) {
                        for p in &mut buf.pos { *p = p.map(|v| v * scale); }
                        transform(&mut buf, basis, offset);
                        out.push((surface, buf));
                    }
                } else {
                    model.pack.draw(
                        Some(i), pivot_centre(&segment.attach), tint, &mut buffers,
                        |[x, y, z]| v.get(x.into(), y.into(), z.into()),
                        |_| 0., model.view,
                    );
                }
                for p in buffers.iter_mut().flat_map(|b| &mut b.pos) {
                    *p = p.map(|v| v * scale);
                }
            } else {
                painted_body_to_mesh(
                    &segment.body,
                    tint,
                    scale,
                    (0, segment.body.vol.ny as usize),
                    EDGE_CUT,
                    pivot_centre(&segment.attach),
                    &mut buffers,
                    stock.and_then(|kind| stock_paint(kind, Some(i))),
                );
            }
            if let SectionArt::Equipped(kind) = art {
                let starts = buffers.each_ref().map(|b| b.pos.len());
                let b = &segment.body;
                polygon::series::draw(kind, b, Some(i), false,
                    pivot_centre(&segment.attach), tint, &mut buffers,
                    |[x,y,z]| b.vol.get(x.into(),y.into(),z.into()), |_|0., None);
                let scale = b.mm as f32 / voxel::unit::WORLD_MM as f32;
                for (buf, start) in buffers.iter_mut().zip(starts) {
                    for p in &mut buf.pos[start..] { *p = p.map(|x| x * scale); }
                }
            }
            for (finish, mut buf) in buffers.into_iter().enumerate() {
                if buf.is_empty() {
                    continue;
                }
                if !model.is_some_and(|m| m.charred) {
                    weather(&mut buf, finish);
                    finish_damage(&mut buf, false);
                }
                transform(&mut buf, basis, offset);
                out.push((Surface::Finish(finish), buf));
            }
        }
    }
    out
}

/// Середина основания корневого тома: юнит вращается вокруг себя,
/// а не вокруг угла, и стоит низом на земле.
pub fn root_centre(b: &UnitBody) -> [f32; 3] {
    [b.vol.nx as f32 * 0.5, 0.0, b.vol.nz as f32 * 0.5]
}

/// Шарнир сегмента — точка его тома, вокруг которой он повёрнут
/// и которой посажен на родителя.
pub fn pivot_centre(a: &Attach) -> [f32; 3] {
    [a.pivot.0 as f32, a.pivot.1 as f32, a.pivot.2 as f32]
}

/// Поворот крепления: крен, потом тангаж, потом рыскание.
///
/// Порядок — часть контракта с телом, и знаки пришпилены тестом:
/// тангаж положительный поднимает нос, рыскание положительное
/// уводит его к `-Z` (тем же знаком, что курс машины), крен
/// положительный кладёт верх к `+Z`.
pub fn attach_rotation(a: &Attach) -> Quat {
    let k = std::f32::consts::TAU / TURN as f32;
    Quat::from_rotation_y(a.yaw as f32 * k)
        * Quat::from_rotation_z(a.pitch as f32 * k)
        * Quat::from_rotation_x(a.roll as f32 * k)
}

/// Место сегмента в системе координат тела: смещение и поворот
/// относительно корня, уже сложенные по цепочке родителей.
///
/// Сущность сегмента несёт это как компонент и каждый кадр ставится
/// в `base + rot * pos` с поворотом `rot * rot_seg`, где `rot` —
/// поворот корпуса (или башни, если `turret`). Иерархии сущностей
/// нет нарочно: положение читается из симуляции каждый кадр, и
/// одна формула на сущность дешевле распространения преобразований
/// по дереву.
#[derive(Component, Clone, Copy, Debug)]
pub struct SegFrame {
    pub pos: Vec3,
    pub rot: Quat,
    /// Едет с вращающейся частью тела: сам сегмент или любой из его
    /// предков прикреплён к башне.
    pub turret: bool,
}

/// Рамки всех сегментов тела по порядку. `per_mm` — мировых единиц
/// в миллиметре: у каждого тома своё ребро, и смещение крепления
/// меряется в вокселях **родителя**.
pub fn segment_frames(b: &UnitBody, per_mm: f32) -> Vec<SegFrame> {
    let mut frames: Vec<SegFrame> = Vec::with_capacity(b.segments.len());
    for s in &b.segments {
        let a = &s.attach;
        let (pos, rot, centre, scale, turret) = if a.parent == 0 {
            (
                Vec3::ZERO,
                Quat::IDENTITY,
                root_centre(b),
                b.mm as f32 * per_mm,
                false,
            )
        } else {
            // Родитель добавлен раньше — это сторожит `push_segment`.
            let k = a.parent as usize - 1;
            let p = &frames[k];
            let ps = &b.segments[k];
            (
                p.pos,
                p.rot,
                pivot_centre(&ps.attach),
                ps.body.mm as f32 * per_mm,
                p.turret,
            )
        };
        let off = Vec3::new(
            (a.at.0 as f32 - centre[0]) * scale,
            (a.at.1 as f32 - centre[1]) * scale,
            (a.at.2 as f32 - centre[2]) * scale,
        );
        frames.push(SegFrame {
            pos: pos + rot * off,
            rot: rot * attach_rotation(a),
            turret: a.turret || turret,
        });
    }
    frames
}

/// Поставить сущность тела: корень — в `base` с поворотом `rot`,
/// сегмент — на своё место в теле, повёрнутом тем же `rot`.
pub fn place(tr: &mut Transform, base: Vec3, rot: Quat, seg: Option<&SegFrame>) {
    match seg {
        Some(s) => {
            tr.translation = base + rot * s.pos;
            tr.rotation = rot * s.rot;
        }
        None => {
            tr.translation = base;
            tr.rotation = rot;
        }
    }
}

/// Две другие оси при данной.
#[inline]
fn others(axis: usize) -> (usize, usize) {
    match axis {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    }
}

/// Координата по оси `k`: поджатая внутрь, если за ребром пусто.
#[inline]
fn edge(hi: bool, cut: bool, bevel: f32) -> f32 {
    match (hi, cut) {
        (true, true) => 1.0 - bevel,
        (true, false) => 1.0,
        (false, true) => bevel,
        (false, false) => 0.0,
    }
}

/// Открытая грань и фаски по её открытым рёбрам.
#[allow(clippy::too_many_arguments)]
fn face(
    axis: usize,
    positive: bool,
    bevel: f32,
    c: [f32; 4],
    tile: Option<paint::Tile>,
    free: &impl Fn(usize, i32) -> bool,
    put: &impl Fn([f32; 3]) -> [f32; 3],
    out: &mut MeshBuf,
) {
    let (u, v) = others(axis);
    let (cu0, cu1) = (free(u, -1), free(u, 1));
    let (cv0, cv1) = (free(v, -1), free(v, 1));
    let (u0, u1) = (edge(false, cu0, bevel), edge(true, cu1, bevel));
    let (v0, v1) = (edge(false, cv0, bevel), edge(true, cv1, bevel));
    let a = if positive { 1.0 } else { 0.0 };

    let pt = |cu: f32, cv: f32, ca: f32| -> [f32; 3] {
        let mut p = [0.0f32; 3];
        p[axis] = ca;
        p[u] = cu;
        p[v] = cv;
        put(p)
    };
    let mut n = [0.0f32; 3];
    n[axis] = if positive { 1.0 } else { -1.0 };
    // Subdivide only painted faces with a colour boundary. Keep the
    // original material, bevels, UV projection and physical voxel intact.
    let mut patch = |l, r, b, t, colour| {
        quad(
            [pt(l, b, a), pt(r, b, a), pt(r, t, a), pt(l, t, a)],
            n,
            colour,
            out,
        );
    };
    if let Some(colours) = tile {
        if colours == [colours[0]; 4] {
            patch(u0, u1, v0, v1, colours[0]);
        } else if colours[0] == colours[2] && colours[1] == colours[3] {
            // Merge both rows when a vertical stripe spans the entire face.
            patch(u0, 0.5, v0, v1, colours[0]);
            patch(0.5, u1, v0, v1, colours[1]);
        } else {
            for (j, (b, t)) in [(v0, 0.5), (0.5, v1)].into_iter().enumerate() {
                let left = colours[j * 2];
                let right = colours[j * 2 + 1];
                if left == right {
                    patch(u0, u1, b, t, left);
                } else {
                    patch(u0, 0.5, b, t, left);
                    patch(0.5, u1, b, t, right);
                }
            }
        }
    } else {
        patch(u0, u1, v0, v1, c);
    }

    // Фаска по каждому открытому ребру. Ребро открыто, когда сосед
    // за ним пуст: тогда у того же воксела открыта и грань в ту
    // сторону, и фаска соединяет две поджатые грани.
    //
    // Ребро принадлежит **двум** открытым граням сразу, и обе хотят
    // поставить на него фаску. Ставит та, у которой ось младше:
    // условие `k > axis` отсекает вторую. Без этого каждая фаска
    // легла бы вдвое, и просвечивала бы сама через себя.
    let sa = if positive { 1.0 - bevel } else { bevel };
    for (k, hi) in [(u, false), (u, true), (v, false), (v, true)] {
        let sgn = if hi { 1 } else { -1 };
        if !free(k, sgn) {
            continue;
        }
        if k > axis {
            continue;
        }
        let (o0, o1) = if k == u { (v0, v1) } else { (u0, u1) };
        let ke = edge(hi, true, bevel);
        let kf = if hi { 1.0 } else { 0.0 };
        let mut fnorm = [0.0f32; 3];
        let inv = std::f32::consts::FRAC_1_SQRT_2;
        fnorm[axis] = if positive { inv } else { -inv };
        fnorm[k] = sgn as f32 * inv;

        let corner = |kc: f32, oc: f32, ac: f32| -> [f32; 3] {
            let mut p = [0.0f32; 3];
            p[axis] = ac;
            p[k] = kc;
            p[if k == u { v } else { u }] = oc;
            put(p)
        };
        // Continue a solid patch over its bevel only if both incident
        // quadrants agree. Ignore unrelated marks on the opposite edge.
        let edge_colour = tile.and_then(|colours| {
            let i = usize::from(hi);
            let (l, r) = if k == u { (i, i + 2) } else { (2 * i, 2 * i + 1) };
            (colours[l] == colours[r]).then_some(colours[l])
        });
        quad(
            [
                corner(ke, o0, a),
                corner(kf, o0, sa),
                corner(kf, o1, sa),
                corner(ke, o1, a),
            ],
            fnorm,
            edge_colour.unwrap_or(c),
            out,
        );
    }
}

/// Уголки: там, где сходятся три фаски, остаётся треугольная дыра.
fn corners(
    bevel: f32,
    c: [f32; 4],
    free: &impl Fn(usize, i32) -> bool,
    put: &impl Fn([f32; 3]) -> [f32; 3],
    out: &mut MeshBuf,
) {
    for hi in 0..8u8 {
        let s = [hi & 1 != 0, hi & 2 != 0, hi & 4 != 0];
        // Уголок есть только там, где все три соседа пусты.
        if !(0..3).all(|k| free(k, if s[k] { 1 } else { -1 })) {
            continue;
        }
        let inv = 1.0 / (3.0f32).sqrt();
        let n = [
            if s[0] { inv } else { -inv },
            if s[1] { inv } else { -inv },
            if s[2] { inv } else { -inv },
        ];
        // Три точки: каждая лежит на своей грани, поджатая по двум
        // другим осям.
        let mut p = [[0.0f32; 3]; 3];
        for (k, slot) in p.iter_mut().enumerate() {
            for a in 0..3 {
                slot[a] = if a == k {
                    if s[a] {
                        1.0
                    } else {
                        0.0
                    }
                } else {
                    edge(s[a], true, bevel)
                };
            }
        }
        tri([put(p[0]), put(p[1]), put(p[2])], n, c, out);
    }
}

/// Четырёхугольник двумя треугольниками. Обход выводится из углов.
fn quad(p: [[f32; 3]; 4], n: [f32; 3], c: [f32; 4], out: &mut MeshBuf) {
    tri([p[0], p[1], p[2]], n, c, out);
    tri([p[0], p[2], p[3]], n, c, out);
}

/// Треугольник. Вырожденный не ставится; отвёрнутый разворачивается.
fn tri(p: [[f32; 3]; 3], n: [f32; 3], c: [f32; 4], out: &mut MeshBuf) {
    let e1 = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
    let e2 = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
    let x = [
        e1[1] * e2[2] - e1[2] * e2[1],
        e1[2] * e2[0] - e1[0] * e2[2],
        e1[0] * e2[1] - e1[1] * e2[0],
    ];
    let dot = x[0] * n[0] + x[1] * n[1] + x[2] * n[2];
    // Порог, а не ноль: фаска нулевой ширины даёт отрезок, и его
    // треугольники не нужны никому.
    if dot.abs() < 1e-9 {
        return;
    }
    let base = out.pos.len() as u32;
    out.pos.extend_from_slice(&p);
    out.nrm.extend_from_slice(&[n, n, n]);
    out.col.extend_from_slice(&[c, c, c]);
    if dot > 0.0 {
        out.idx.extend_from_slice(&[base, base + 1, base + 2]);
    } else {
        out.idx.extend_from_slice(&[base, base + 2, base + 1]);
    }
}

/// Surface wear shared by the live battlefield and the energy range.
pub fn weather(buf: &mut MeshBuf, finish: usize) {
    for j in 0..buf.pos.len() {
        let p = Vec3::from(buf.pos[j]) - Vec3::from(buf.nrm[j]) * 0.08;
        let q = p.floor();
        let grain = (q.dot(Vec3::new(17.1, 7.7, 23.3)).sin() * 437.1)
            .fract()
            .abs();
        let patch = (p.x * 0.27 + (p.z * 0.32).sin() * 1.8 + p.y * 0.19).sin();
        let dust = (1.0 - p.y.max(0.0) / 18.0).clamp(0.0, 1.0);
        let shade = 0.78 + grain * 0.07 + patch * 0.055;
        for a in 0..3 {
            buf.col[j][a] *= shade;
        }
        if finish == 0 {
            for (a, tint) in [0.05, 0.035, 0.017].into_iter().enumerate() {
                buf.col[j][a] = buf.col[j][a] * (1.0 - dust * 0.22) + tint * dust * 0.22;
            }
        }
        if finish == 2 {
            buf.col[j][0] *= 0.035;
            buf.col[j][1] *= 0.07;
            buf.col[j][2] *= 0.1;
        }
    }
}

/// Scuffed material is driven by the authoritative local damage journal.
/// A removed neighbour exposes bare steel; a surviving dent darkens only its
/// own voxel. This never invents a hole from a scalar health percentage.
pub fn damage_marks(
    buf: &mut MeshBuf,
    body: &UnitBody,
    dents: &voxel::impact::Dents,
    removed: &std::collections::BTreeSet<voxel::impact::Cell>,
    scale: f32,
    centre: [f32; 3],
) {
    for i in 0..buf.pos.len() {
        let p = Vec3::from(buf.pos[i]) / scale + Vec3::from(centre) - Vec3::from(buf.nrm[i]) * 0.12;
        let at = p.floor().as_ivec3().to_array();
        if at.iter().any(|v| *v < 0 || *v > 254) {
            continue;
        }
        let c = at.map(|v| v as u8);
        let dent = dents.contains_key(&c);
        let cut = SIDES.iter().any(|(d, _, _)| {
            let n = std::array::from_fn::<_, 3, _>(|a| at[a] + d[a]);
            n.iter().all(|v| *v >= 0 && *v <= 254)
                && scars::same_frame(c[1], n[1] as u8, body.turret_y)
                && removed.contains(&n.map(|v| v as u8))
        });
        if !dent && !cut {
            continue;
        }
        let [x, y, z] = c.map(|v| v as usize);
        if x >= body.vol.nx as usize || y >= body.vol.ny as usize || z >= body.vol.nz as usize {
            continue;
        }
        // Keep core emission identifiable; the finish material handles its glow.
        if body.part_at(x, y, z) == voxel::Part::Core {
            continue;
        }
        scuff(&mut buf.col[i], p, cut);
        if dent {
            for a in 0..3 {
                buf.pos[i][a] -= buf.nrm[i][a] * scale * 0.08;
            }
        }
    }
}

fn scuff(col: &mut [f32; 4], p: Vec3, cut: bool) {
    let grain = ((p.x * 13.7 + p.y * 29.1 + p.z * 7.3).sin() * 127.3)
        .fract()
        .abs();
    let steel = if cut {
        0.075 + grain * 0.08
    } else {
        0.025 + grain * 0.035
    };
    for c in &mut col[..3] {
        *c = *c * 0.2 + steel * 0.8;
    }
}

/// Faceted panels and studio bodies already displaced shared corners
/// together during fitting; darken quads by their authoritative owning cell.
fn owned_damage_marks(
    buf: &mut MeshBuf,
    faces: &[FaceOwner],
    body: &UnitBody,
    dents: &voxel::impact::Dents,
    removed: &std::collections::BTreeSet<voxel::impact::Cell>,
) {
    debug_assert_eq!(buf.col.len(), faces.len() * 4);
    for (i, (quad, &face)) in buf.col.chunks_exact_mut(4).zip(faces).enumerate() {
        let c = face.cell;
        let [x, y, z] = c.map(usize::from);
        if body.part_at(x, y, z) == voxel::Part::Core {
            continue;
        }
        let dent = dents.get(&c).copied().unwrap_or(0) > 0;
        // Only a missing neighbour on this side exposes the cut surface.
        let cut = !removed.is_empty() && face.neighbour().is_some_and(|p| {
            scars::same_frame(c[1], p[1], body.turret_y) && removed.contains(&p)
        });
        if !dent && !cut {
            continue;
        }
        let p = Vec3::from(c.map(f32::from)) + Vec3::splat(0.5);
        buf.scars.push((4 * i..4 * i + 4, if cut { 0. } else { 1. }));
        for col in quad {
            scuff(col, p, cut);
        }
    }
}

#[cfg(test)]
mod section_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn raised_panel_uses_existing_triangles_and_opens_around_missing_backing() {
        use super::*;
        use voxel::unit::{Part, FINISH_PLATE, RAISED_TOP};
        let mut body = UnitBody::new_scaled(4, 1, 4, 1, 500);
        for z in 0..4 {
            for x in 0..4 {
                body.set(x, 0, z, Part::Armour);
                body.set_finish(x, 0, z, FINISH_PLATE);
            }
        }
        let mesh = |b: &UnitBody| {
            let mut buffers = std::array::from_fn(|_| MeshBuf::default());
            body_to_mesh(b, [1.0; 3], 1.0, (0, 1), 0.0, [0.0; 3], &mut buffers);
            buffers.into_iter().find(|b| !b.is_empty()).unwrap()
        };
        let height = |b: &MeshBuf, x: f32, z: f32| {
            b.pos.iter().filter(|p| p[0] == x && p[2] == z)
                .map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max)
        };
        let flat = mesh(&body);
        for z in 0..4 {
            for x in 0..4 {
                body.set_finish(x, 0, z, FINISH_PLATE | RAISED_TOP);
            }
        }
        let raised = mesh(&body);
        assert_eq!(raised.idx.len(), flat.idx.len());
        assert_eq!(raised.col, flat.col);
        assert_eq!(height(&raised, 0.0, 2.0), 1.0);
        assert!((height(&raised, 2.0, 2.0) - 1.4).abs() < 0.0001);
        body.remove(1, 0, 1);
        assert_eq!(height(&mesh(&body), 2.0, 2.0), 1.0);
    }

    #[test]
    fn spider_piston_tapers_between_full_width_fittings_in_its_own_frame() {
        use super::*;
        let spider = voxel::unit::spider();
        for leg in &spider.legs {
            assert!(spider.segments[usize::from(leg.shin)].body.piston_rod);
            assert!(!spider.segments[usize::from(leg.thigh)].body.piston_rod);
        }
        let rod = &spider.segments[usize::from(spider.legs[0].shin)].body;
        for centre in [[0.0; 3], [4.0, 2.0, 3.0]] {
            let mut buffers = std::array::from_fn(|_| MeshBuf::default());
            body_to_mesh(rod, [1.0; 3], 1.0, (0, 5), 0.0, centre, &mut buffers);
            for (x, expected) in [(1.0, 5.0), (8.0, 4.55), (15.0, 5.0)] {
                let top = buffers.iter().flat_map(|b| &b.pos)
                    .filter(|p| (p[0] + centre[0] - x).abs() < 0.001)
                    .map(|p| p[1] + centre[1])
                    .fold(f32::NEG_INFINITY, f32::max);
                assert!((top - expected).abs() < 0.001, "rod at {x}: {top}");
            }
        }
    }

    #[test]
    fn bounded_section_meshes_match_full_scans_for_every_unit_and_attachment() {
        use sim_core::{
            blast::RangeUnit,
            burst::chunk::{Chunk, Shape},
        };
        for kind in modding::range::RangeUnitKind::ALL {
            let mut unit = RangeUnit::of_kind(kind, [240, 64, 240]);
            unit.motion.drive.head = fx::angle::FULL / 7;
            unit.turret_pitch = fx::angle::FULL / 24;
            unit.update_pose(-fx::angle::FULL / 11);
            for part in 0..=unit.body.segments.len() {
                let source = if part == 0 {
                    &unit.body
                } else {
                    &unit.body.segments[part - 1].body
                };
                let mut cells = Vec::new();
                let mut count = [0; 2];
                for z in 0..source.vol.nz {
                    for y in 0..source.vol.ny {
                        let layer = usize::from(source.turret_y > 0 && y >= source.turret_y);
                        for x in 0..source.vol.nx {
                            if source.vol.get(x as usize, y as usize, z as usize)
                                && (u32::from(x) + 3 * u32::from(y) + 7 * u32::from(z)) % 11 != 0
                                && count[layer] < 96
                            {
                                count[layer] += 1;
                                cells.push([x, y, z]);
                            }
                        }
                    }
                }
                if cells.is_empty() {
                    continue;
                }
                let mut shape = Shape::default();
                for &c in &cells {
                    shape.add(c, source.turret_y);
                }
                let frames = if part == 0 {
                    [
                        unit.root_frame(0),
                        unit.root_frame(usize::from(source.turret_y)),
                    ]
                } else {
                    [unit.seg_frames[part - 1]; 2]
                };
                let mut chunk = Chunk::new(0, 1, cells, frames, shape);
                if part > 0 {
                    chunk = chunk.in_segment((part - 1) as u8);
                }
                let tint = crate::look::side_tint()[1];
                let sparse = super::section_to_mesh_impl::<true, false>(
                    &unit.body,
                    &chunk,
                    tint,
                    super::SectionArt::Plain,
                    None,
                );
                let full = super::section_to_mesh_impl::<false, false>(
                    &unit.body,
                    &chunk,
                    tint,
                    super::SectionArt::Plain,
                    None,
                );
                assert_eq!(sparse.len(), full.len(), "{kind:?} part={part}");
                for ((fa, a), (fb, b)) in sparse.iter().zip(&full) {
                    assert_eq!(fa, fb);
                    assert_eq!(a.pos, b.pos);
                    assert_eq!(a.nrm, b.nrm);
                    assert_eq!(a.col, b.col);
                    assert_eq!(a.uv, b.uv);
                    assert_eq!(a.tan, b.tan);
                    assert_eq!(a.idx, b.idx);
                }
            }
        }
    }
    #[test]
    fn a_persistent_corpse_mesh_keeps_the_hole_through_its_hull() {
        let mut template = voxel::unit::tank();
        // The cut is in the root volume. Attached, rotated volumes have their
        // own occupancy and do not yet participate in root penetration.
        template.segments.clear();
        let mut source = template.clone();
        let c = template.core;
        let lo = [0, c.1, c.2];
        let hi = [template.vol.nx, c.1 + 2, c.2 + 2];
        let mut shape = sim_core::burst::chunk::Shape::from_body(&template);
        for z in lo[2]..hi[2] {
            for y in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    if source.remove(x as usize, y as usize, z as usize) {
                        shape.remove([x, y, z], source.turret_y);
                    }
                }
            }
        }
        // Hull and turret frames of an unrotated unit at the origin with no
        // target: both point along its heading.
        let root = sim_core::damage::Frame::new(
            &template,
            sim_core::damage::V3::ZERO,
            0,
            sim_core::damage::V3::UP,
        );
        let frames = [root, root];
        let chunk = sim_core::burst::chunk::Chunk::from_body(
            0,
            0,
            std::sync::Arc::new(source),
            frames,
            shape,
        );
        let mesh = super::section_to_mesh(&template, &chunk);
        assert!(!mesh.is_empty());
        let offset = [chunk.centre.x, chunk.centre.y, chunk.centre.z]
            .map(|v| v.raw() as f32 / fx::ONE_RAW as f32);
        let scale = template.mm as f32 / voxel::unit::WORLD_MM as f32;
        for (_, buf) in mesh {
            for p in buf.pos {
                let local = std::array::from_fn::<_, 3, _>(|a| {
                    (p[a] + offset[a]) / scale + super::root_centre(&template)[a]
                });
                assert!(
                    !(0..3).all(|a| local[a] > lo[a] as f32 + 0.001 && local[a] < hi[a] as f32 - 0.001),
                    "vertex {local:?}, cut {lo:?}..{hi:?}, frames {:?}",
                    frames.map(|f| [f.base, f.x, f.y, f.z])
                );
            }
        }
    }

    #[test]
    fn detached_geometry_matches_the_captured_pose_and_collision_envelope() {
        let body = voxel::unit::tank();
        // A hull at (300, 20, 300) heading a seventh of a turn, its turret
        // turned at a target 200 units along +z: the two frames differ.
        let base = sim_core::damage::V3::new(
            fx::Fx::from_int(300),
            fx::Fx::from_int(20),
            fx::Fx::from_int(300),
        );
        let up = sim_core::damage::V3::UP;
        let aim = fx::angle::atan2(fx::Fx::from_int(200).raw(), 0);
        let frames = [
            sim_core::damage::Frame::new(&body, base, fx::angle::FULL / 7, up),
            sim_core::damage::Frame::new(&body, base, aim, up),
        ];
        let mut shape = sim_core::burst::chunk::Shape::default();
        let mut cells = Vec::new();
        for z in 0..body.vol.nz {
            for y in 0..body.vol.ny {
                for x in 0..body.vol.nx {
                    if body.vol.get(x as usize, y as usize, z as usize) && x > body.vol.nx / 2 {
                        let c = [x, y, z];
                        shape.add(c, body.turret_y);
                        cells.push(c);
                    }
                }
            }
        }
        let chunk = sim_core::burst::chunk::Chunk::new(0, 0, cells, frames, shape);
        let mesh = super::section_to_mesh(&body, &chunk);
        assert!(!mesh.is_empty());
        let lo = chunk.bounds.0.map(|v| v.raw() as f32 / fx::ONE_RAW as f32);
        let hi = chunk.bounds.1.map(|v| v.raw() as f32 / fx::ONE_RAW as f32);
        for (_, buf) in &mesh {
            assert_eq!(buf.pos.len(), buf.nrm.len());
            assert_eq!(buf.pos.len(), buf.col.len());
            for p in &buf.pos {
                for k in 0..3 {
                    assert!(p[k] >= lo[k] - 0.001 && p[k] <= hi[k] + 0.001);
                }
            }
            for tri in buf.idx.as_chunks::<3>().0 {
                let a = Vec3::from_array(buf.pos[tri[0] as usize]);
                let b = Vec3::from_array(buf.pos[tri[1] as usize]);
                let c = Vec3::from_array(buf.pos[tri[2] as usize]);
                let n = Vec3::from_array(buf.nrm[tri[0] as usize]);
                assert!((b - a).cross(c - a).dot(n) > 0.0);
            }
        }
    }

    use super::*;
    use voxel::unit::Part;

    fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    }
    fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    }

    fn cube(n: usize) -> UnitBody {
        let mut b = UnitBody::new(n as u8, n as u8, n as u8, 1);
        for z in 0..n {
            for y in 0..n {
                for x in 0..n {
                    b.set(x, y, z, Part::Armour);
                }
            }
        }
        b
    }

    fn split(b: &UnitBody, bevel: f32) -> [MeshBuf; crate::look::FINISHES] {
        let mut bufs: [MeshBuf; crate::look::FINISHES] =
            std::array::from_fn(|_| MeshBuf::default());
        body_to_mesh(
            b,
            [0.3, 0.5, 0.9],
            1.0,
            (0, 255),
            bevel,
            root_centre(b),
            &mut bufs,
        );
        bufs
    }

    fn near(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 2e-3
    }

    /// **Знаки углов крепления пришпилены.** Тангаж положительный
    /// поднимает нос, рыскание положительное уводит его к `-Z`
    /// (как курс машины), крен положительный кладёт верх к `+Z`.
    /// Тело пишет углы в этих знаках; разойдись они — лобовой лист
    /// лёг бы на моторный отсек.
    #[test]
    fn attachment_angles_turn_the_way_the_body_says() {
        let flat = Attach::flat((0, 0, 0), (0, 0, 0));
        let x = |a: Attach| attach_rotation(&a) * Vec3::X;
        assert!(
            near(
                x(Attach {
                    pitch: TURN / 4,
                    ..flat
                }),
                Vec3::Y
            ),
            "тангаж не поднимает нос"
        );
        assert!(
            near(
                x(Attach {
                    yaw: TURN / 4,
                    ..flat
                }),
                -Vec3::Z
            ),
            "рыскание не туда"
        );
        assert!(
            near(
                attach_rotation(&Attach {
                    roll: TURN / 4,
                    ..flat
                }) * Vec3::Y,
                Vec3::Z
            ),
            "крен не туда"
        );
        // Наведённое крепление смотрит туда, куда просили, и в
        // плоскости, и с наклоном.
        let d = x(Attach::aimed((0, 0, 0), (0, 0, 0), (3, -4, 0)));
        assert!(
            near(d, Vec3::new(0.6, -0.8, 0.0)),
            "наведение в плоскости: {d:?}"
        );
        let want = Vec3::new(-2.0, -2.0, -1.0).normalize();
        let d = x(Attach::aimed((0, 0, 0), (0, 0, 0), (-2, -2, -1)));
        assert!(
            near(d, want),
            "наведение с рысканием: {d:?} вместо {want:?}"
        );
    }

    /// **Сегмент стоит там, где сказано крепление, и едет
    /// за родителем.** Меш сегмента строится вокруг шарнира,
    /// а рамка кладёт шарнир в точку крепления родителя.
    #[test]
    fn a_segment_rides_where_its_attachment_says() {
        let mut root = cube(4);
        // Лист на переднем нижнем ребре, носом вверх на сорок пять.
        root.push_segment(
            Attach {
                pitch: TURN / 8,
                ..Attach::flat((4, 0, 2), (0, 0, 1))
            },
            cube(2),
        );
        // Потомок на дальнем конце листа, башенный.
        root.push_segment(
            Attach {
                parent: 1,
                turret: true,
                ..Attach::flat((2, 0, 1), (0, 0, 1))
            },
            cube(1),
        );
        let f = segment_frames(&root, 1.0 / root.mm as f32);
        assert_eq!(f.len(), 2);
        // Корень серединой в начале координат: (4, 0, 2) − (2, 0, 2).
        assert!(near(f[0].pos, Vec3::new(2.0, 0.0, 0.0)), "{:?}", f[0].pos);
        assert!(!f[0].turret);
        // Потомок: два воксела вдоль листа, поднятого на сорок пять.
        let r = std::f32::consts::FRAC_1_SQRT_2 * 2.0;
        assert!(near(f[1].pos, Vec3::new(2.0 + r, r, 0.0)), "{:?}", f[1].pos);
        assert!(f[1].turret, "потомок башенного сегмента едет с башней");
        assert!(
            f[1].rot.dot(f[0].rot).abs() > 0.9999,
            "потомок без своего поворота повёрнут иначе"
        );

        // Меш сегмента — вокруг шарнира: у листа 2×2×2 с шарниром
        // (0, 0, 1) координаты лежат в [0, 2]×[0, 2]×[−1, 1].
        let seg = &root.segments[0];
        let mut bufs: [MeshBuf; crate::look::FINISHES] =
            std::array::from_fn(|_| MeshBuf::default());
        body_to_mesh(
            &seg.body,
            [0.5; 3],
            1.0,
            (0, 255),
            0.0,
            pivot_centre(&seg.attach),
            &mut bufs,
        );
        let pos = &bufs[crate::look::Finish::Plate as usize].pos;
        assert!(!pos.is_empty());
        for p in pos {
            assert!((0.0..=2.0).contains(&p[0]) && (0.0..=2.0).contains(&p[1]));
            assert!(
                (-1.0..=1.0).contains(&p[2]),
                "сегмент не вокруг шарнира: {p:?}"
            );
        }

        // Постановка: корень в базе, сегмент — в базе плюс повёрнутое
        // смещение.
        let mut tr = Transform::IDENTITY;
        let rot = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        place(&mut tr, Vec3::new(10.0, 0.0, 0.0), rot, Some(&f[0]));
        assert!(
            near(tr.translation, Vec3::new(10.0, 0.0, -2.0)),
            "{:?}",
            tr.translation
        );
        place(&mut tr, Vec3::new(10.0, 0.0, 0.0), rot, None);
        assert!(near(tr.translation, Vec3::new(10.0, 0.0, 0.0)));
    }

    /// Кадры сегментов симуляции (ADR-278) и рендера совпадают: одна и та
    /// же точка сегмента ложится в одно и то же место мира у обоих, для
    /// каждого сегмента танка и шагохода, включая цепочки родителей.
    #[test]
    fn simulation_segment_frames_match_the_renderer() {
        for body in [voxel::unit::tank(), voxel::unit::strider()] {
            let base = sim_core::damage::V3::new(
                fx::Fx::from_int(100),
                fx::Fx::from_int(16),
                fx::Fx::from_int(100),
            );
            let root = sim_core::damage::Frame::new(&body, base, 0, sim_core::damage::V3::UP);
            let sim = sim_core::damage::segment_frames(&root, &body, 0, 0);
            let per_mm = 1.0 / voxel::unit::WORLD_MM as f32;
            let render = segment_frames(&body, per_mm);
            let origin = Vec3::new(100.0, 16.0, 100.0);
            for (i, seg) in body.segments.iter().enumerate() {
                let pivot = Vec3::from(pivot_centre(&seg.attach));
                let scale = seg.body.mm as f32 * per_mm;
                for cell in [
                    Vec3::ZERO,
                    Vec3::new(seg.body.vol.nx as f32, 0.0, 0.0),
                    Vec3::new(0.0, seg.body.vol.ny as f32, seg.body.vol.nz as f32),
                ] {
                    let expected =
                        origin + render[i].pos + render[i].rot * ((cell - pivot) * scale);
                    let got = sim[i].world([
                        fx::Fx::from_int(cell.x as i32),
                        fx::Fx::from_int(cell.y as i32),
                        fx::Fx::from_int(cell.z as i32),
                    ]);
                    let got = Vec3::new(
                        got.x.to_f64_lossy() as f32,
                        got.y.to_f64_lossy() as f32,
                        got.z.to_f64_lossy() as f32,
                    );
                    // Синус симуляции табличный: расхождение с плавающей
                    // точкой рендера — доли градуса, миллиметры на метре.
                    assert!(
                        got.distance(expected) < 0.06,
                        "segment {i} cell {cell:?}: simulation {got:?}, renderer {expected:?}"
                    );
                }
            }
        }
    }

    /// **Отделка красит воксель, а не роль.** Трак танка — броня,
    /// но резина; без кода он лёг бы в буфер краски.
    #[test]
    fn finish_codes_route_the_voxel_to_their_own_buffer() {
        let tank = voxel::unit::tank();
        let bufs = split(&tank, 0.0);
        assert!(
            !bufs[crate::look::Finish::Rubber as usize].idx.is_empty(),
            "траки не резина"
        );
        assert!(
            !bufs[crate::look::Finish::Steel as usize].idx.is_empty(),
            "катки не сталь"
        );
        assert!(
            !bufs[crate::look::Finish::Gun as usize].idx.is_empty(),
            "ствол не воронёный"
        );
        // Сегменты в корневой меш не попадают: у них свой.
        assert!(!tank.segments.is_empty(), "у танка нет наклонных листов");
    }

    /// Все отделки в один буфер — для проверок, которым отделка
    /// безразлична: геометрия от разделения не меняется.
    fn build(b: &UnitBody, bevel: f32) -> MeshBuf {
        let mut out = MeshBuf::default();
        for buf in split(b, bevel) {
            let base = out.pos.len() as u32;
            out.pos.extend_from_slice(&buf.pos);
            out.nrm.extend_from_slice(&buf.nrm);
            out.col.extend_from_slice(&buf.col);
            out.idx.extend(buf.idx.iter().map(|i| i + base));
        }
        out
    }

    /// **Тело расходится по отделкам, и ничего при этом не теряется.**
    ///
    /// Разделение на буферы — чисто раскладка: сумма частей обязана
    /// совпасть с целым до треугольника. Промах здесь выглядит как
    /// дыра в корпусе, и заметить его на снимке трудно: не хватать
    /// будет ровно тех граней, которые и так внутри строя.
    #[test]
    fn the_body_splits_by_finish_and_loses_nothing() {
        let tank = voxel::unit::tank();
        let bufs = split(&tank, BEVEL);
        let whole = build(&tank, BEVEL);
        let parts: usize = bufs.iter().map(|b| b.idx.len()).sum();
        assert_eq!(parts, whole.idx.len(), "при раскладке пропали треугольники");
        // Не меньше трёх непустых: броня, ствол, сенсор. Одна —
        // значит отделка не различается вовсе.
        let used = bufs.iter().filter(|b| !b.idx.is_empty()).count();
        assert!(used >= 3, "танк лёг всего в {used} отделок");
        // Ядро внутри брони, наружу оно граней не даёт.
        assert!(
            bufs[crate::look::Finish::Core as usize].idx.is_empty(),
            "ядро видно снаружи целого танка"
        );
    }

    /// **Каждый треугольник смотрит наружу.**
    ///
    /// На фаске эта ловушка злее, чем на плоском развороте: обходов
    /// втрое больше, и выписанные руками врали на 520 треугольниках
    /// танка. Теперь обход выводится из углов, и тест это сторожит.
    #[test]
    fn every_triangle_faces_outwards() {
        let buf = build(&voxel::unit::tank(), BEVEL);
        assert!(!buf.idx.is_empty(), "танк не дал ни одного треугольника");
        let mut bad = 0;
        for t in buf.idx.chunks(3) {
            let (a, b, c) = (
                buf.pos[t[0] as usize],
                buf.pos[t[1] as usize],
                buf.pos[t[2] as usize],
            );
            let n = buf.nrm[t[0] as usize];
            let x = cross(sub(b, a), sub(c, a));
            if x[0] * n[0] + x[1] * n[1] + x[2] * n[2] <= 0.0 {
                bad += 1;
            }
        }
        assert_eq!(bad, 0, "{bad} треугольников отвёрнуты");
    }

    /// **Нулевая фаска даёт ровно плоский разворот.**
    ///
    /// Заодно проверяет, что вырожденные четырёхугольники фаски
    /// выбрасываются, а не остаются отрезками в буфере.
    #[test]
    fn a_zero_bevel_is_the_plain_unfolding() {
        let buf = build(&cube(3), 0.0);
        assert_eq!(buf.idx.len(), 6 * 9 * 6, "не шесть граней по девять квадов");
    }

    /// **Одинокий воксель скруглён со всех сторон.**
    ///
    /// Умеренная фаска даёт шесть граней, двенадцать скосов и восемь
    /// уголков. Без уголков на месте вершины остаётся треугольная
    /// дыра, и видно её только на просвет.
    #[test]
    fn a_lone_voxel_is_rounded_on_every_edge_and_corner() {
        let buf = build(&cube(1), 0.2);
        assert_eq!(buf.idx.len(), (6 + 12) * 6 + 8 * 3);
    }

    /// **На половине воксель — октаэдр: куб спилен целиком.**
    ///
    /// Фаска ест с обеих сторон, поэтому на половине и грани,
    /// и скосы схлопываются в отрезки, а остаются только восемь
    /// уголков — то есть ровно восемь треугольных граней.
    ///
    /// Это не крайний случай, который «как-нибудь отработает»:
    /// половина — умолчание (`BEVEL`), и форма при нём обязана
    /// оставаться замкнутой, а не рассыпаться на дыры.
    #[test]
    fn at_half_a_voxel_the_cube_is_cut_to_an_octahedron() {
        let buf = build(&cube(1), 0.5);
        assert_eq!(buf.idx.len(), 8 * 3, "не восемь граней — это не октаэдр");
        // Замкнутость: у октаэдра шесть вершин, и каждая принадлежит
        // четырём граням. Дыра сломала бы это соотношение.
        let mut corners: Vec<[i32; 3]> = buf
            .pos
            .iter()
            .map(|p| {
                [
                    (p[0] * 64.0) as i32,
                    (p[1] * 64.0) as i32,
                    (p[2] * 64.0) as i32,
                ]
            })
            .collect();
        corners.sort_unstable();
        corners.dedup();
        assert_eq!(corners.len(), 6, "вершин не шесть: {corners:?}");
    }

    /// **Фаска ставится только по настоящим углам.**
    ///
    /// Внутри плоской плиты соседи есть, и рёбра между ними ровные.
    /// Если бы фаска шла по каждому ребру подряд, броня пошла бы
    /// бороздами, а геометрия выросла бы на порядок.
    #[test]
    fn only_real_corners_are_rounded() {
        let slab = {
            let mut b = UnitBody::new(5, 1, 5, 1);
            for z in 0..5 {
                for x in 0..5 {
                    b.set(x, 0, z, Part::Armour);
                }
            }
            b
        };
        let round = build(&slab, BEVEL);
        let plain = build(&slab, 0.0);
        let extra = (round.idx.len() - plain.idx.len()) / 3;
        assert!(extra > 0, "фасок нет вовсе");
        // Двадцать пять вокселей по двенадцать рёбер — триста; фасок
        // должно быть в разы меньше, потому что внутренние рёбра ровные.
        assert!(
            extra < 150,
            "треугольников фаски {extra}: они ставятся и между соседями"
        );
    }

    /// **Цена названа числом.**
    #[test]
    fn the_bevel_costs_what_it_costs() {
        let tank = voxel::unit::tank();
        let (plain, round) = (build(&tank, 0.0), build(&tank, BEVEL));
        let k = round.idx.len() as f32 / plain.idx.len() as f32;
        // Замерено: 1.20 раза на танке. Мало — и это хорошо: внутри
        // брони рёбра ровные, фаску получают только настоящие углы.
        // Верхняя граница сторожит обратное — фаску по каждому ребру,
        // которая утроила бы геометрию ни за что.
        assert!(
            (1.05..2.0).contains(&k),
            "фаска изменила геометрию в {k:.2} раза — это не похоже на фаску"
        );
    }
}
