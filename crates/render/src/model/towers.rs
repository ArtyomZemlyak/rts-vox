//! Stock surface art adds colour only. World cells, chips and loose pieces
//! all read the same occupied coordinates from UnitBody.
use super::{root_centre, MeshBuf, UnitBody};
use crate::look::FINISHES;
use modding::range::RangeUnitKind;

type Cell = [u8; 3];

fn dimensions(body: &UnitBody) -> Cell {
    [body.vol.nx, body.vol.ny, body.vol.nz]
}

pub(super) fn tiles(kind: RangeUnitKind, body: &UnitBody) -> Option<&'static str> {
    match (kind, dimensions(body), body.turret_y) {
        (RangeUnitKind::Crawler, [184, 52, 80], 52) => Some(include_str!(
            "../../../../data/asset-studio/crawler/nautilus/tiles.txt"
        )),
        (RangeUnitKind::TurretT1, [36, 30, 36], 13) => Some(include_str!(
            "../../../../data/asset-studio/turrets/t1/tiles.txt"
        )),
        (RangeUnitKind::TurretT2, [48, 42, 48], 17) => Some(include_str!(
            "../../../../data/asset-studio/turrets/t2/tiles.txt"
        )),
        _ => None,
    }
}

/// Keep opposing surfaces closed at the turntable, even if it rotates.
pub fn tower_mesh(
    kind: RangeUnitKind,
    current: &UnitBody,
    upper: bool,
    tint: [f32; 3],
    outs: &mut [MeshBuf; FINISHES],
    dent: impl Fn(Cell) -> f32,
) -> Option<super::Owners> {
    let art = tiles(kind, current)?;
    let (lo, hi) = if upper {
        (current.turret_y, current.vol.ny)
    } else {
        (0, current.turret_y)
    };
    if lo == hi {
        return Some(std::array::from_fn(|_| Vec::new()));
    }
    Some(super::raster::layer_mesh(
        current,
        tint,
        root_centre(current),
        outs,
        art,
        lo..hi,
        dent,
    ))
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
    fn occupied(body: &UnitBody, cell: Cell) -> bool {
        let [x, y, z] = cell.map(usize::from);
        body.vol.get(x, y, z)
    }

    #[test]
    fn stock_cells_stay_on_their_own_planes_with_flat_light_and_quarter_paint() {
        use super::super::{raster::detached_mesh, Owners};
        use bevy::math::Vec3;
        let mut bad = [0_usize; 3];
        for (kind, body) in models()
            .into_iter()
            .chain([(RangeUnitKind::Crawler, voxel::unit::crawler())])
        {
            assert!(!body.has_cuts());
            let centre = root_centre(&body);
            let mut verify = |mesh: &[MeshBuf; FINISHES], owners: &Owners| {
                let mut counts = [0_usize; 3];
                let mut quarters = 0;
                for (buf, group) in mesh.iter().zip(owners) {
                    assert_eq!(buf.pos.len(), 4 * group.len());
                    for (i, face) in group.iter().enumerate() {
                        assert!(occupied(&body, face.cell));
                        let outward = face.outward();
                        let cell = Vec3::from(face.cell.map(f32::from));
                        let mut off_grid = false;
                        for j in i * 4..i * 4 + 4 {
                            let p = Vec3::from(buf.pos[j]) + Vec3::from(centre) - cell;
                            let q = p * 2.;
                            off_grid |= q.round() != q
                                || p.min_element() < 0.
                                || p.max_element() > 1.
                                || (p - Vec3::splat(0.5)).dot(outward) != 0.5;
                            quarters += usize::from(p.round() != p);
                        }
                        counts[0] += usize::from(off_grid);
                        counts[1] += usize::from(
                            buf.nrm[4 * i..4 * i + 4]
                                .iter()
                                .any(|n| Vec3::from(*n) != outward),
                        );
                        counts[2] += usize::from(
                            buf.col[4 * i..4 * i + 4]
                                .iter()
                                .any(|c| *c != buf.col[4 * i]),
                        );
                    }
                }
                eprintln!("{kind:?} off-grid / tilted / gradient {counts:?}");
                for (sum, n) in bad.iter_mut().zip(counts) {
                    *sum += n;
                }
                quarters
            };
            for upper in [false, true] {
                if upper && body.turret_y == body.vol.ny {
                    continue;
                }
                let mut intact = std::array::from_fn(|_| MeshBuf::default());
                let faces = tower_mesh(kind, &body, upper, [0.4; 3], &mut intact, |_| 0.).unwrap();
                assert!(
                    verify(&intact, &faces) > 0,
                    "missing quadrant art on {kind:?}"
                );
                let mut opened = body.clone();
                let [x, y, z] = faces.iter().flatten().next().unwrap().cell.map(usize::from);
                assert!(opened.remove(x, y, z));
                let mut damaged = std::array::from_fn(|_| MeshBuf::default());
                let rem = tower_mesh(kind, &opened, upper, [0.4; 3], &mut damaged, |_| 0.).unwrap();
                verify(&damaged, &rem);
                // Detached pieces have a smaller temporary grid and their own pivot.
                let cells = faces
                    .iter()
                    .flatten()
                    .map(|f| f.cell)
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .map(|p| {
                        let [x, y, z] = p.map(usize::from);
                        (p, body.part_at(x, y, z), body.finish_at(x, y, z))
                    })
                    .collect::<Vec<_>>();
                let mut loose = std::array::from_fn(|_| MeshBuf::default());
                let cut = detached_mesh(
                    &body,
                    &cells,
                    [0.4; 3],
                    centre,
                    &mut loose,
                    tiles(kind, &body).unwrap(),
                    |p| p,
                    |_| 0.,
                );
                verify(&loose, &cut);
            }
        }
        assert_eq!(bad, [0; 3], "shifted, tilted, gradient-shaded cell faces");
    }

    #[test]
    fn studio_grid_matches_the_physical_volume_including_air() {
        for (kind, body, surface) in [
            (
                RangeUnitKind::Crawler,
                voxel::unit::crawler(),
                include_bytes!("../../../../data/asset-studio/crawler/nautilus/surface.bin")
                    .as_slice(),
            ),
            (
                RangeUnitKind::TurretT1,
                voxel::unit::turret_t1(),
                include_bytes!("../../../../data/asset-studio/turrets/t1/surface.bin").as_slice(),
            ),
            (
                RangeUnitKind::TurretT2,
                voxel::unit::turret_t2(),
                include_bytes!("../../../../data/asset-studio/turrets/t2/surface.bin").as_slice(),
            ),
        ] {
            let [w, h, d] = dimensions(&body).map(usize::from);
            assert_eq!(surface.len(), w * h * d);
            for (i, &code) in surface.iter().enumerate() {
                let (x, y, z) = (i % w, i / w % h, i / w / h);
                assert!(code <= FINISHES as u8);
                assert_eq!(body.vol.get(x, y, z), code != 0);
                assert_eq!(body.finish_at(x, y, z), code);
            }
            let art = tiles(kind, &body).unwrap();
            let mut next = 0;
            for tile in modding::range::RangeBody::micro_tiles(art) {
                let (i, face, colors) = tile.unwrap();
                assert!(i >= next && surface[i] > 0 && face < 6);
                assert!(colors.iter().all(|&c| (1..=FINISHES as u8).contains(&c)));
                next = i + 1;
            }
            assert!(next > 0);
            let status = body.status(&mut voxel::topo::unit::CoreBufs::new());
            assert!(
                status.alive && status.weapon && status.detached == 0,
                "{kind:?} {status:?}"
            );
            if kind == RangeUnitKind::Crawler {
                assert!(status.engine);
                assert!(occupied(&body, [43, 35, 10]));
                assert!(!occupied(&body, [43, 35, 15]));
                assert_eq!(body.finish_at(43, 35, 18), voxel::unit::FINISH_DISPLAY);
            }
        }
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
}
