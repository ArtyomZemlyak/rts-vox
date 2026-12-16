//! Export intact stock volumes in the renderer's rest pose for the offline gallery.
use bevy::prelude::{Quat, Vec3};
use modding::range::RangeUnitKind;
use render::{look, model};
use sim_core::blast::RangeUnit;
use std::io::{BufWriter, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::path::PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("expected output directory")?,
    );
    std::fs::create_dir_all(&dir)?;
    // The full roster also includes the GLB-native machines. Keep individual
    // names for existing offline gallery jobs.
    let all = std::env::args().nth(2).as_deref() == Some("--fleet");
    let names = if all {
        RangeUnitKind::ALL
            .into_iter()
            .map(|k| format!("{k:?}"))
            .collect::<Vec<_>>()
    } else {
        std::env::args().skip(2).collect()
    };
    for name in names {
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
        let mut roles = Vec::new();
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
                        if all {
                            roles.push(if finish == 0 {
                                0
                            } else {
                                body.part_at(x, y, z) as u8 + 1
                            });
                        }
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
        if all {
            std::fs::write(dir.join(format!("{name}.roles")), roles)?;
        }
        std::fs::write(
            dir.join(format!("{name}.json")),
            serde_json::to_vec(&parts)?,
        )?;
        println!("{name}: {} volumes, {} mm", parts.len(), root.mm);
    }
    Ok(())
}
