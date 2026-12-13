use super::*;
use modding::range::RangeUnitKind;
use sim_core::{
    burst::chunk::{Chunk, Shape},
    damage::{Frame, V3},
};

fn loose(body: &UnitBody) -> Chunk {
    let frame = Frame::new(body, V3::ZERO, 0, V3::UP);
    let mut cells = Vec::new();
    for z in 0..body.vol.nz {
        for y in 0..body.vol.ny {
            for x in 0..body.vol.nx {
                if body.vol.get(x as usize, y as usize, z as usize) {
                    cells.push([x, y, z]);
                }
            }
        }
    }
    Chunk::new(0, 0, cells, [frame; 2], Shape::from_body(body)).with_turret_y(body.turret_y)
}

// Compare to the live mesh, not a stored triangle count. A shape redesign
// must carry through to large pieces and persistently saved wrecks.
#[test]
fn detached_towers_match_live_halves_with_a_cut_and_overhanging_trim() {
    for (kind, template) in [
        (RangeUnitKind::TurretT1, voxel::unit::turret_t1()),
        (RangeUnitKind::TurretT2, voxel::unit::turret_t2()),
    ] {
        let mut damaged = template.clone();
        for z in 0..damaged.vol.nz {
            for y in 0..damaged.vol.ny {
                for x in 0..damaged.vol.nx {
                    if x < damaged.vol.nx / 3 || (x == damaged.vol.nx / 2 && z < damaged.vol.nz / 2)
                    {
                        damaged.remove(x as usize, y as usize, z as usize);
                    }
                }
            }
        }
        let piece = loose(&damaged);
        let saved = Chunk::from_body(
            0,
            0,
            std::sync::Arc::new(damaged.clone()),
            piece.frames,
            Shape::from_body(&damaged),
        );
        let tint = [0.2; 3];
        let mut live = Vec::new();
        for upper in [false, true] {
            let mut buffers = std::array::from_fn(|_| MeshBuf::default());
            tower_mesh(kind, &damaged, upper, tint, &mut buffers, |_| 0.0).unwrap();
            live.extend(
                buffers
                    .into_iter()
                    .enumerate()
                    .filter(|(_, b)| !b.is_empty()),
            );
        }
        assert!(!live.is_empty());
        for chunk in [&piece, &saved] {
            let mesh = section_with_art(&template, chunk, tint, SectionArt::Stock(kind));
            let offset = Vec3::from(
                [chunk.centre.x, chunk.centre.y, chunk.centre.z]
                    .map(|v| v.raw() as f32 / fx::ONE_RAW as f32),
            );
            assert_eq!(live.len(), mesh.len());
            for ((f, a), (g, b)) in live.iter().zip(&mesh) {
                assert_eq!(f, g);
                assert_eq!(a.pos.len(), b.pos.len());
                assert_eq!(a.idx.len(), b.idx.len());
                for (p, q) in a.pos.iter().zip(&b.pos) {
                    assert!(
                        (Vec3::from(*p) - Vec3::from(*q) - offset).length() < 0.001,
                        "{kind:?} {p:?} {q:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn detached_raster_keeps_original_tile_address_and_world_scale() {
    let mut body = UnitBody::new_scaled(12, 8, 10, 1, 200);
    body.set(8, 3, 5, voxel::Part::Armour);
    let piece = loose(&body);
    let tile = format!("{:05x}01234", (5 * 8 + 3) * 12 + 8);
    let mesh = section_with_art(&body, &piece, [0.2; 3], SectionArt::Raster(&tile));
    assert_eq!(
        mesh.iter().map(|(_, b)| b.pos.len()).sum::<usize>(),
        (5 + 4) * 4
    );
    let extent = mesh
        .iter()
        .flat_map(|(_, b)| &b.pos)
        .map(|p| Vec3::from(*p).abs().max_element())
        .fold(0.0, f32::max);
    assert!((0.4..=1.0).contains(&extent), "{extent}");
}

#[test]
fn loose_stock_segments_keep_paint_while_custom_bodies_stay_plain() {
    for (kind, root) in [
        (RangeUnitKind::Tank, voxel::unit::tank()),
        (RangeUnitKind::Strider, voxel::unit::strider()),
    ] {
        let i = (0..root.segments.len())
            .find(|&i| stock_paint(kind, Some(i)).is_some())
            .unwrap();
        let piece = loose(&root.segments[i].body).in_segment(i as u8);
        let tint = [0.2; 3];
        let stock = section_with_art(&root, &piece, tint, SectionArt::Stock(kind));
        let plain = section_to_mesh_tinted(&root, &piece, tint);
        assert!(
            stock.iter().map(|(_, b)| b.pos.len()).sum::<usize>()
                > plain.iter().map(|(_, b)| b.pos.len()).sum::<usize>()
        );
    }
}
