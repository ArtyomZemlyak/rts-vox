//! Alternate volumes for the stock sentries and mining crawler. The simulation owns
//! the original grid. Bind overhanging trim to the nearest occupied cell on
//! the same side of the turntable, once per template.
use super::{raster_body_to_mesh, root_centre, MeshBuf, UnitBody};
use crate::look::FINISHES;
use modding::range::RangeUnitKind;
use std::{collections::VecDeque, sync::OnceLock};
use voxel::unit::Part;

type Cell = [u8; 3];

struct Shell {
    dims: Cell,
    split: u8,
    owners: Vec<Cell>,
    // Inverse mapping for detached sections. Follow only the visual cells of
    // the owners in this piece, even if trim overhangs its physical bounds.
    overhang: f32,
    first: Vec<u32>,
    next: Vec<u32>,
    surface: &'static [u8],
    tiles: &'static str,
}

fn index([x, y, z]: Cell, dims: Cell) -> usize {
    (z as usize * dims[1] as usize + y as usize) * dims[0] as usize + x as usize
}

fn dimensions(body: &UnitBody) -> Cell {
    [body.vol.nx, body.vol.ny, body.vol.nz]
}

fn occupied(body: &UnitBody, cell: Cell) -> bool {
    let [x, y, z] = cell.map(usize::from);
    body.vol.get(x, y, z)
}

impl Shell {
    fn new(template: UnitBody, surface: &'static [u8], tiles: &'static str) -> Self {
        let dims = dimensions(&template);
        assert_eq!(
            surface.len(),
            dims.map(usize::from).iter().product::<usize>()
        );
        let empty = [255; 3];
        let mut owners = vec![empty; surface.len()];
        let mut queue = VecDeque::new();
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let p = [x, y, z];
                    if occupied(&template, p) {
                        owners[index(p, dims)] = p;
                        queue.push_back(p);
                    }
                }
            }
        }
        while let Some(p) = queue.pop_front() {
            for axis in 0..3 {
                for step in [1, u8::MAX] {
                    let mut q = p;
                    q[axis] = q[axis].wrapping_add(step);
                    if q[axis] >= dims[axis]
                        || (q[1] < template.turret_y) != (p[1] < template.turret_y)
                    {
                        continue;
                    }
                    let slot = index(q, dims);
                    if owners[slot] == empty {
                        owners[slot] = owners[index(p, dims)];
                        queue.push_back(q);
                    }
                }
            }
        }
        assert!(!owners.contains(&empty));
        let mut first = vec![u32::MAX; surface.len()];
        let mut next = first.clone();
        let [nx, ny, _] = dims.map(usize::from);
        let mut reach = 0;
        for (i, &code) in surface.iter().enumerate() {
            if code != 0 {
                let p = [i % nx, i / nx % ny, i / nx / ny];
                let distance = p
                    .into_iter()
                    .zip(owners[i])
                    .map(|(a, b)| a.abs_diff(usize::from(b)).pow(2))
                    .sum::<usize>();
                reach = reach.max(distance);
                next[i] = std::mem::replace(&mut first[index(owners[i], dims)], i as u32);
            }
        }
        Self {
            overhang: (reach as f32).sqrt() * f32::from(template.mm)
                / f32::from(voxel::unit::WORLD_MM),
            first,
            next,
            dims,
            split: template.turret_y,
            owners,
            surface,
            tiles,
        }
    }
}

fn shell(kind: RangeUnitKind) -> Option<&'static Shell> {
    static T1: OnceLock<Shell> = OnceLock::new();
    static T2: OnceLock<Shell> = OnceLock::new();
    static CRAWLER: OnceLock<Shell> = OnceLock::new();
    match kind {
        RangeUnitKind::Crawler => Some(CRAWLER.get_or_init(|| {
            Shell::new(
                voxel::unit::crawler(),
                include_bytes!("../../../../data/asset-studio/crawler/nautilus/surface.bin"),
                include_str!("../../../../data/asset-studio/crawler/nautilus/tiles.txt"),
            )
        })),
        RangeUnitKind::TurretT1 => Some(T1.get_or_init(|| {
            Shell::new(
                voxel::unit::turret_t1(),
                include_bytes!("../../../../data/asset-studio/turrets/t1/surface.bin"),
                include_str!("../../../../data/asset-studio/turrets/t1/tiles.txt"),
            )
        })),
        RangeUnitKind::TurretT2 => Some(T2.get_or_init(|| {
            Shell::new(
                voxel::unit::turret_t2(),
                include_bytes!("../../../../data/asset-studio/turrets/t2/surface.bin"),
                include_str!("../../../../data/asset-studio/turrets/t2/tiles.txt"),
            )
        })),
        _ => None,
    }
}

/// Extra world-space margin for visual hit testing, independent of rotation.
pub fn tower_overhang(kind: RangeUnitKind) -> f32 {
    shell(kind).map_or(0.0, |art| art.overhang)
}

pub(super) fn detached(
    kind: RangeUnitKind,
    template: &UnitBody,
    cells: impl Iterator<Item = Cell>,
) -> Option<(Vec<(Cell, Part, u8)>, &'static str, impl Fn(Cell) -> Cell)> {
    let art = shell(kind)?;
    if dimensions(template) != art.dims || template.turret_y != art.split {
        return None;
    }
    let [nx, ny, _] = art.dims.map(usize::from);
    let mut visible = Vec::new();
    for cell in cells {
        if !(0..3).all(|a| cell[a] < art.dims[a]) {
            continue;
        }
        let mut cursor = art.first[index(cell, art.dims)];
        while cursor != u32::MAX {
            let i = cursor as usize;
            let p = [(i % nx) as u8, (i / nx % ny) as u8, (i / nx / ny) as u8];
            visible.push((p, Part::Armour, art.surface[i]));
            cursor = art.next[i];
        }
    }
    Some((visible, art.tiles, move |p| art.owners[index(p, art.dims)]))
}

/// Render each half separately so both contact surfaces remain closed when rotated.
pub fn tower_mesh(
    kind: RangeUnitKind,
    current: &UnitBody,
    upper: bool,
    tint: [f32; 3],
    outs: &mut [MeshBuf; FINISHES],
    dent: impl Fn(Cell) -> f32,
) -> Option<super::Owners> {
    let art = shell(kind)?;
    let dims @ [nx, ny, nz] = dimensions(current);
    if dims != art.dims || current.turret_y != art.split {
        return None;
    }
    if upper && art.split == ny {
        return Some(std::array::from_fn(|_| Vec::new()));
    }
    let mut visual = UnitBody::new_scaled(nx, ny, nz, 1, current.mm);
    let rows = if upper {
        current.turret_y..ny
    } else {
        0..current.turret_y
    };
    for z in 0..nz {
        for y in rows.clone() {
            for x in 0..nx {
                let i = index([x, y, z], dims);
                let code = art.surface[i];
                if code != 0 && occupied(current, art.owners[i]) {
                    let [x, y, z] = [x, y, z].map(usize::from);
                    visual.set(x, y, z, Part::Armour);
                    visual.set_finish(x, y, z, code);
                }
            }
        }
    }
    let owner = |p| art.owners[index(p, dims)];
    let mut quads =
        raster_body_to_mesh(&visual, tint, root_centre(current), outs, art.tiles, |p| {
            dent(owner(p))
        });
    for p in quads.iter_mut().flatten() {
        p.cell = owner(p.cell);
    }
    Some(quads)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models() -> [(RangeUnitKind, UnitBody); 2] {
        [
            (RangeUnitKind::TurretT1, voxel::unit::turret_t1()),
            (RangeUnitKind::TurretT2, voxel::unit::turret_t2()),
        ]
    }

    #[test]
    fn tower_owners_and_tiles_are_valid_on_both_layers() {
        for (kind, body) in models() {
            let art = shell(kind).unwrap();
            assert!(std::ptr::eq(art, shell(kind).unwrap()));
            let [nx, ny, nz] = dimensions(&body);
            for z in 0..nz {
                for y in 0..ny {
                    for x in 0..nx {
                        let p = [x, y, z];
                        let i = index(p, art.dims);
                        let owner = art.owners[i];
                        assert!(occupied(&body, owner));
                        assert_eq!(y < body.turret_y, owner[1] < body.turret_y);
                        if occupied(&body, p) {
                            assert_eq!(owner, p);
                        }
                        assert!(art.surface[i] <= FINISHES as u8);
                        assert_eq!(
                            art.surface[i],
                            art.surface[index([x, y, nz - 1 - z], art.dims)]
                        );
                    }
                }
            }
            assert_eq!(art.tiles.len() % 10, 0);
            let mut next = 0;
            for tile in modding::range::RangeBody::micro_tiles(art.tiles) {
                let (i, face, colors) = tile.unwrap();
                assert!(i >= next && art.surface[i] > 0 && face < 6);
                assert!(colors.iter().all(|&c| (1..=FINISHES as u8).contains(&c)));
                next = i + 1;
            }
            assert!(next > 0);
        }
        assert!(shell(RangeUnitKind::Tank).is_none());
        assert!(shell(RangeUnitKind::ArtilleryTurretT2).is_none());
    }

    #[test]
    fn tower_mesh_keeps_pivots_team_tint_and_removed_cells() {
        for (kind, template) in models() {
            let mut triangles = 0;
            let mut team_vertices = 0;
            for upper in [false, true] {
                let draw = |body: &UnitBody, tint| {
                    let mut out = std::array::from_fn(|_| MeshBuf::default());
                    let owners = tower_mesh(kind, body, upper, tint, &mut out, |_| 0.0).unwrap();
                    (out, owners)
                };
                let (blue, owners) = draw(&template, [0.1, 0.2, 0.4]);
                let (red, other) = draw(&template, [0.5, 0.1, 0.1]);
                assert_eq!(owners, other);
                for (i, mesh) in blue.iter().enumerate() {
                    triangles += mesh.idx.len() / 3;
                    assert_eq!(mesh.pos, red[i].pos);
                    assert_eq!(mesh.pos.len(), 4 * owners[i].len());
                    assert_eq!(mesh.uv.len(), mesh.pos.len());
                    assert!(mesh.nrm.iter().flatten().all(|n| n.is_finite()));
                    assert!(owners[i]
                        .iter()
                        .all(|p| (p.cell[1] >= template.turret_y) == upper));
                    team_vertices += mesh
                        .col
                        .iter()
                        .zip(&red[i].col)
                        .filter(|(a, b)| a != b)
                        .count();
                }
                let cell = owners.iter().flatten().next().unwrap().cell;
                let mut damaged = template.clone();
                let [x, y, z] = cell.map(usize::from);
                assert!(damaged.remove(x, y, z));
                let (_, after) = draw(&damaged, [0.1, 0.2, 0.4]);
                assert!(after
                    .iter()
                    .flatten()
                    .all(|p| p.cell != cell && occupied(&damaged, p.cell)));
                assert!(occupied(&template, cell));
            }
            assert!(team_vertices > 500);
            eprintln!("{kind:?}: {triangles} triangles and {team_vertices} team vertices");
        }
    }

    #[test]
    fn crawler_has_registered_galleries_and_drill_owners() {
        let kind = RangeUnitKind::Crawler;
        let demo = modding::range::RangeLayout::from_ron(include_str!(
            "../../../../data/asset-studio/crawler/nautilus/demo.ron"
        )).unwrap();
        assert!(demo.units.iter().any(|u| u.kind == kind));
        let art = shell(kind).unwrap();
        let body = voxel::unit::crawler();
        assert_eq!(dimensions(&body), art.dims);
        assert_eq!(body.turret_y, art.dims[1]);
        let mut tiles = 0;
        let mut next = 0;
        for tile in modding::range::RangeBody::micro_tiles(art.tiles) {
            let (i, face, _) = tile.unwrap();
            assert!(i >= next && art.surface[i] != 0 && matches!(face, 2 | 4 | 5));
            next = i + 1;
            tiles += 1;
        }
        assert!(tiles > 1000);
        let mut rotor = 0;
        for (i, &finish) in art.surface.iter().enumerate() {
            if finish == 0 {
                continue;
            }
            assert!(finish <= FINISHES as u8);
            let owner = art.owners[i];
            assert!(occupied(&body, owner));
            let [x, y, z] = owner.map(usize::from);
            if body.part_at(x, y, z) == Part::Weapon {
                // In particular, no projecting fork detail may rotate with the disk.
                assert_eq!(index(owner, art.dims), i);
                rotor += 1;
            }
        }
        assert!(rotor > 20_000);
        // The gallery is hollow in the artwork only. Its wall, air gap and
        // coolant cell have separate damage owners in the solid stock body.
        for z in [10, 15, 18] {
            let p = [43, 35, z];
            assert!(occupied(&body, p));
            assert_eq!(art.owners[index(p, art.dims)], p);
        }
        assert_ne!(art.surface[index([43, 35, 10], art.dims)], 0);
        assert_eq!(art.surface[index([43, 35, 15], art.dims)], 0);
        assert_eq!(
            art.surface[index([43, 35, 18], art.dims)],
            voxel::unit::FINISH_DISPLAY
        );
    }
}
