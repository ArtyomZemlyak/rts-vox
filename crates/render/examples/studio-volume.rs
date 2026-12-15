//! Export intact stock volumes in the renderer's rest pose for the offline gallery.
use bevy::prelude::{Quat, Vec3};
use modding::range::RangeUnitKind;
use render::{look, model};
use sim_core::blast::RangeUnit;
use std::io::{BufWriter, Write};

// Bake quantized offsets from the same shared corners as the game. The
// gallery keeps its own colours, section planes and orthographic camera.
fn facets(dir: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    use std::collections::BTreeMap;
    for name in std::fs::read_to_string(dir.join("jobs.txt"))?.lines() {
        let input = std::fs::read(dir.join(format!("{name}.grid")))?;
        let [nx, ny, nz, split] = input[..4].try_into().unwrap();
        let data = &input[4..];
        let (w, h) = (usize::from(nx), usize::from(ny));
        assert_eq!(data.len(), w * h * usize::from(nz));
        let mut out = BufWriter::new(std::fs::File::create(dir.join(format!("{name}.planes")))?);
        for (upper, rows) in [(0, 0..split), (1, split..ny)] {
            if rows.is_empty() {
                continue;
            }
            let mut body = voxel::UnitBody::new(nx, ny, nz, 1);
            for (i, &v) in data.iter().enumerate() {
                let y = i / w % h;
                if v != 0 && rows.contains(&(y as u8)) {
                    body.set(i % w, y, i / w / h, voxel::Part::Armour);
                }
            }
            let mut buffers = std::array::from_fn(|_| render::geom::MeshBuf::default());
            model::raster_body_to_mesh(&body, [1.; 3], [0.; 3], &mut buffers, "", |_| 0.);
            let mut nodes = BTreeMap::new();
            for p in buffers.iter().flat_map(|b| &b.pos) {
                let addr = p.map(|x| x.round() as u8);
                let delta = p.map(|x| ((x - x.round()) * 256.).round() as i8 as u8);
                if delta != [0; 3] {
                    nodes.insert(addr, delta);
                }
            }
            for (cell, offset) in nodes {
                out.write_all(&[upper])?;
                out.write_all(&cell)?;
                out.write_all(&offset)?;
            }
        }
        out.flush()?;
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::path::PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("expected output directory")?,
    );
    std::fs::create_dir_all(&dir)?;
    if std::env::args().nth(2).as_deref() == Some("--facets") {
        return facets(&dir);
    }
    for name in std::env::args().skip(2) {
        let kind = RangeUnitKind::ALL
            .into_iter()
            .find(|k| format!("{k:?}") == name)
            .ok_or("unknown unit kind")?;
        let unit = RangeUnit::of_kind(kind, [0; 3]);
        let root = &unit.body;
        let frames = model::segment_frames(root, 1.0 / f32::from(root.mm));
        let mut out = BufWriter::new(std::fs::File::create(dir.join(format!("{name}.bin")))?);
        let mut parts = Vec::new();
        let mut protected = Vec::new();
        for layer in 0..=root.segments.len() {
            let (body, pivot, pos, rot) = if layer == 0 {
                (root, model::root_centre(root), Vec3::ZERO, Quat::IDENTITY)
            } else {
                let seg = &root.segments[layer - 1];
                let frame = frames[layer - 1];
                (
                    &seg.body,
                    model::pivot_centre(&seg.attach),
                    frame.pos,
                    frame.rot,
                )
            };
            let size = [body.vol.nx, body.vol.ny, body.vol.nz].map(usize::from);
            let scale = f32::from(body.mm) / f32::from(root.mm);
            let origin = pos - rot * Vec3::from(pivot) * scale;
            let axes = [Vec3::X, Vec3::Y, Vec3::Z].map(|v| (rot * v * scale).to_array());
            parts.push(serde_json::json!({"size":size,"split":body.turret_y,"mm":body.mm,"origin":origin.to_array(),"axes":axes}));
            for z in 0..size[2] {
                for y in 0..size[1] {
                    for x in 0..size[0] {
                        let finish = if body.vol.get(x, y, z) {
                            look::finish_of(body.finish_at(x, y, z), body.part_at(x, y, z)) as u8
                                + 1
                        } else {
                            0
                        };
                        protected.push(u8::from(
                            finish != 0 && body.part_at(x, y, z) != voxel::Part::Armour,
                        ));
                        out.write_all(&[finish])?;
                    }
                }
            }
        }
        out.flush()?;
        std::fs::write(dir.join(format!("{name}.locked")), protected)?;
        std::fs::write(
            dir.join(format!("{name}.json")),
            serde_json::to_vec(&parts)?,
        )?;
        println!("{name}: {} volumes, {} mm", parts.len(), root.mm);
    }
    Ok(())
}
