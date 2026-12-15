//! Cosmetic paint in the local coordinates of a stock volume. Never store
//! this on UnitBody: simulation, collision and authored overrides stay intact.
use crate::look;
use modding::range::RangeUnitKind;

pub type Tile = [[f32; 4]; 4];

#[derive(Clone, Copy)]
pub struct Paint {
    // Sorted records: volume, x, y, z, signed face, four local quadrant codes.
    records: &'static [[u8; 9]],
    layer: u8,
}

pub fn stock_paint(kind: RangeUnitKind, segment: Option<usize>) -> Option<Paint> {
    let bytes: &[u8] = match kind {
        RangeUnitKind::PryahaT4 => include_bytes!("../../../../data/asset-studio/pryaha/paint.bin"),
        RangeUnitKind::KupelT4 => include_bytes!("../../../../data/asset-studio/kupel/paint.bin"),
        RangeUnitKind::Strider => include_bytes!("../../../../data/asset-studio/strider/paint.bin"),
        RangeUnitKind::Tank => {
            include_bytes!("../../../../data/asset-studio/tank-t1/facets/paint.bin")
        }
        RangeUnitKind::Spider => include_bytes!("../../../../data/asset-studio/spider/paint.bin"),
        RangeUnitKind::KilFactoryT1 => include_bytes!("../../../../data/asset-studio/kil/t1.bin"),
        RangeUnitKind::KilFactoryT2 => include_bytes!("../../../../data/asset-studio/kil/t2.bin"),
        RangeUnitKind::KilFactoryT3 => include_bytes!("../../../../data/asset-studio/kil/t3.bin"),
        RangeUnitKind::KilFactoryT4 => include_bytes!("../../../../data/asset-studio/kil/t4.bin"),
        _ => return None,
    };
    let layer = match segment {
        Some(i) => u8::try_from(i).ok()?.checked_add(1)?,
        None => 0,
    };
    let (all, tail) = bytes.as_chunks::<9>();
    debug_assert!(tail.is_empty());
    let first = all.partition_point(|record| record[0] < layer);
    let last = all.partition_point(|record| record[0] <= layer);
    (first < last).then_some(Paint {
        records: &all[first..last],
        layer,
    })
}

impl Paint {
    pub(super) fn root(self) -> bool {
        self.layer == 0
    }

    pub(super) fn tile(
        self,
        at: [i32; 3],
        side: usize,
        palette: &[[f32; 4]; look::FINISHES],
    ) -> Option<Tile> {
        let [x, y, z] = at.map(|a| a as u8);
        let key = [self.layer, x, y, z, side as u8];
        let index = self
            .records
            .binary_search_by(|row| row[..5].cmp(&key))
            .ok()?;
        let row = self.records[index];
        Some(std::array::from_fn(|i| {
            palette[usize::from(row[i + 5]) - 1]
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{geom::MeshBuf, model};
    use bevy::prelude::Vec3;

    #[test]
    fn stock_paint_has_only_exterior_keys_and_valid_palette_codes() {
        for (kind, root) in [
            (RangeUnitKind::PryahaT4, voxel::unit::pryaha()),
            (RangeUnitKind::KupelT4, voxel::unit::kupel()),
            (RangeUnitKind::Tank, voxel::unit::tank()),
            (RangeUnitKind::Strider, voxel::unit::strider()),
            (RangeUnitKind::Spider, voxel::unit::spider()),
            (RangeUnitKind::KilFactoryT1, voxel::unit::kil_factory(1)),
            (RangeUnitKind::KilFactoryT2, voxel::unit::kil_factory(2)),
            (RangeUnitKind::KilFactoryT3, voxel::unit::kil_factory(3)),
            (RangeUnitKind::KilFactoryT4, voxel::unit::kil_factory(4)),
        ] {
            let mut count = 0;
            for layer in 0..=root.segments.len() {
                let Some(paint) = stock_paint(kind, layer.checked_sub(1)) else {
                    continue;
                };
                let body = if layer == 0 {
                    &root
                } else {
                    &root.segments[layer - 1].body
                };
                let dims = [body.vol.nx, body.vol.ny, body.vol.nz].map(i32::from);
                assert!(paint
                    .records
                    .windows(2)
                    .all(|pair| pair[0][..5] < pair[1][..5]));
                for row in paint.records {
                    let [_, x, y, z, side, ..] = *row;
                    let cell = [x, y, z].map(i32::from);
                    let solid = |p: [i32; 3]| {
                        p.iter().zip(dims).all(|(&x, n)| x >= 0 && x < n)
                            && body.vol.get(p[0] as usize, p[1] as usize, p[2] as usize)
                    };
                    assert!(solid(cell));
                    let [x, y, z] = cell.map(|c| c as usize);
                    assert_eq!(body.part_at(x, y, z), voxel::unit::Part::Armour);
                    assert!(!body.piston_rod);
                    assert_eq!(body.surface_at(x, y, z) & voxel::unit::RAISED_TOP, 0);
                    let dir = model::SIDES[side as usize].0;
                    assert!(!solid(std::array::from_fn(|i| cell[i] + dir[i])));
                    assert!(row[5..]
                        .iter()
                        .all(|c| (1..=look::FINISHES as u8).contains(c)));
                    count += 1;
                }
            }
            let minimum = match kind {
                RangeUnitKind::KilFactoryT1 | RangeUnitKind::KilFactoryT2
                | RangeUnitKind::KilFactoryT3 | RangeUnitKind::KilFactoryT4 => 1000,
                _ => 2000,
            };
            assert!(count > minimum, "{kind:?}: {count} painted faces");
        }
        assert!(stock_paint(RangeUnitKind::Base, None).is_none());
        // Nautilus uses its own studio material grid. Do not mix in the retired livery.
        assert!(stock_paint(RangeUnitKind::Crawler, None).is_none());
        assert!(stock_paint(RangeUnitKind::Tank, Some(255)).is_none());
    }

    fn area(mesh: &MeshBuf) -> f64 {
        mesh.pos
            .chunks_exact(3)
            .map(|p| {
                let [a, b, c] = [0, 1, 2].map(|i| Vec3::from_array(p[i]));
                (b - a).cross(c - a).length() as f64 * 0.5
            })
            .sum()
    }

    #[test]
    fn stock_paint_keeps_all_material_areas_and_team_colours() {
        let body = voxel::unit::tank();
        let build = |tint, paint| {
            let mut out = std::array::from_fn(|_| MeshBuf::default());
            model::painted_body_to_mesh(
                &body,
                tint,
                1.,
                (0, body.turret_y as usize),
                0.35,
                model::root_centre(&body),
                &mut out,
                paint,
            );
            out
        };
        let skin = stock_paint(RangeUnitKind::Tank, None);
        let blue = [0.14, 0.3, 0.4];
        let before = build(blue, None);
        let after = build(blue, skin);
        let other = build([0.44, 0.17, 0.12], skin);
        for i in 0..look::FINISHES {
            assert_eq!(before[i].is_empty(), after[i].is_empty());
            assert!((area(&before[i]) - area(&after[i])).abs() < 0.01);
            assert_eq!(after[i].pos, other[i].pos);
            assert_eq!(after[i].uv.len(), after[i].pos.len());
        }
        assert_ne!(before[0].col.len(), after[0].col.len());
        let team = after[0]
            .col
            .iter()
            .zip(&other[0].col)
            .filter(|(a, b)| a != b)
            .count();
        assert!(team > 1000 && team < after[0].col.len() - 1000);
    }

    #[test]
    fn stock_paint_keeps_all_rest_pose_layers_and_reports_mesh_cost() {
        for (kind, root) in [
            (RangeUnitKind::PryahaT4, voxel::unit::pryaha()),
            (RangeUnitKind::KupelT4, voxel::unit::kupel()),
            (RangeUnitKind::Tank, voxel::unit::tank()),
            (RangeUnitKind::Strider, voxel::unit::strider()),
            (RangeUnitKind::Spider, voxel::unit::spider()),
            (RangeUnitKind::KilFactoryT1, voxel::unit::kil_factory(1)),
            (RangeUnitKind::KilFactoryT2, voxel::unit::kil_factory(2)),
            (RangeUnitKind::KilFactoryT3, voxel::unit::kil_factory(3)),
            (RangeUnitKind::KilFactoryT4, voxel::unit::kil_factory(4)),
        ] {
            let mut totals = [0; 2];
            let mut check = |body: &voxel::unit::UnitBody, pivot, rows, segment| {
                let build = |paint| {
                    let mut out = std::array::from_fn(|_| MeshBuf::default());
                    model::painted_body_to_mesh(
                        body, [0.3; 3], 1.0, rows, 0.35, pivot, &mut out, paint,
                    );
                    out
                };
                let old = build(None);
                let new = build(stock_paint(kind, segment));
                for (a, b) in old.iter().zip(&new) {
                    totals[0] += a.idx.len() / 3;
                    totals[1] += b.idx.len() / 3;
                    assert_eq!(a.is_empty(), b.is_empty());
                    assert!((area(a) - area(b)).abs() < 0.01);
                    for axis in 0..3 {
                        let bounds = |buf: &MeshBuf| {
                            buf.pos
                                .iter()
                                .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
                                    (lo.min(p[axis]), hi.max(p[axis]))
                                })
                        };
                        assert_eq!(bounds(a), bounds(b));
                    }
                }
            };
            let split = usize::from(root.turret_y);
            for rows in [(0, split), (split, usize::MAX)] {
                check(&root, model::root_centre(&root), rows, None);
            }
            for (i, s) in root.segments.iter().enumerate() {
                check(
                    &s.body,
                    model::pivot_centre(&s.attach),
                    (0, usize::MAX),
                    Some(i),
                );
            }
            eprintln!(
                "{kind:?} rest pose triangles {} -> {}",
                totals[0], totals[1]
            );
        }
    }
}
