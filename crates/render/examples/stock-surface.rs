//! Export the stock display surfaces in their rest pose for Voxel Studio.
use bevy::prelude::{Quat, Vec3};
use modding::range::RangeUnitKind;
use render::{look, model};
use sim_core::blast::RangeUnit;
use std::io::{BufWriter, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let name = args.next().ok_or("expected unit kind and output file")?;
    let kind = RangeUnitKind::ALL
        .into_iter()
        .find(|k| format!("{k:?}") == name)
        .ok_or("unknown stock unit")?;
    let unit = RangeUnit::of_kind(kind, [0; 3]);
    let root = &unit.body;
    let frames = model::segment_frames(root, 1.0 / f32::from(root.mm));
    let mut out = BufWriter::new(std::fs::File::create(
        args.next().ok_or("missing output path")?,
    )?);
    let mut count = 0;
    for layer in 0..=root.segments.len() {
        let (body, pivot, pos, rot) = if layer == 0 {
            (root, model::root_centre(root), Vec3::ZERO, Quat::IDENTITY)
        } else {
            let segment = &root.segments[layer - 1];
            let frame = frames[layer - 1];
            (
                &segment.body,
                model::pivot_centre(&segment.attach),
                frame.pos,
                frame.rot,
            )
        };
        let scale = f32::from(body.mm) / f32::from(root.mm);
        let dims = [body.vol.nx, body.vol.ny, body.vol.nz];
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let [a, b, c] = [x, y, z].map(usize::from);
                    if !body.vol.get(a, b, c) {
                        continue;
                    }
                    let finish = look::finish_of(body.finish_at(a, b, c), body.part_at(a, b, c));
                    let centre = Vec3::new(x as f32, y as f32, z as f32) + Vec3::splat(0.5);
                    for side in 0..6 {
                        let axis = side / 2;
                        let sign = if side % 2 == 0 { 1 } else { -1 };
                        let mut q = [x, y, z].map(i32::from);
                        q[axis] += sign;
                        if (0..i32::from(dims[axis])).contains(&q[axis])
                            && body.vol.get(q[0] as usize, q[1] as usize, q[2] as usize)
                        {
                            continue;
                        }
                        let dir = |i| [Vec3::X, Vec3::Y, Vec3::Z][i];
                        let normal = dir(axis) * sign as f32;
                        let p = pos + rot * (centre + normal * 0.5 - Vec3::from(pivot)) * scale;
                        let vector = |i| (rot * dir(i) * scale).to_array();
                        let face = (
                            [u8::try_from(layer)?, x, y, z, side as u8],
                            // A dark paint seam on a panel accepts livery. Keep
                            // dedicated parts and shaped surfaces locked.
                            if body.part_at(a, b, c) != voxel::unit::Part::Armour
                                || body.piston_rod
                                || body.surface_at(a, b, c) & voxel::unit::RAISED_TOP != 0
                            {
                                -(finish as i16 + 1)
                            } else {
                                finish as i16 + 1
                            },
                            p.to_array(),
                            vector((axis + 1) % 3),
                            vector((axis + 2) % 3),
                            (rot * normal).to_array(),
                        );
                        serde_json::to_writer(&mut out, &face)?;
                        writeln!(out)?;
                        count += 1;
                    }
                }
            }
        }
    }
    out.flush()?;
    println!(
        "{name}: {count} faces in {} volumes, {} mm root grid",
        frames.len() + 1,
        root.mm
    );
    Ok(())
}
