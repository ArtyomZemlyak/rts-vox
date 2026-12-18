//! Export intact stock volumes in the renderer's rest pose for the offline gallery.
use bevy::prelude::{Quat, Vec3};
use modding::range::RangeUnitKind;
use render::{look, model};
use sim_core::blast::RangeUnit;
use std::collections::BTreeSet;
use std::io::{BufWriter, Write};

struct Cli {
    dir: std::path::PathBuf,
    all: bool,
    joints: bool,
    names: Vec<String>,
}

fn parse_cli() -> Result<Cli, Box<dyn std::error::Error>> {
    let mut args = std::env::args_os();
    let _bin = args.next();
    let dir_os = args.next().ok_or("expected output directory")?;
    if matches!(dir_os.to_str(), Some("--fleet" | "--joints" | "--help" | "-h")) {
        return Err("expected output directory first".into());
    }
    let dir = std::path::PathBuf::from(dir_os);
    let (mut all, mut joints) = (false, false);
    let (mut explicit, mut seen) = (Vec::new(), BTreeSet::new());
    for raw in args {
        let arg = raw.into_string().map_err(|_| "arguments must be UTF-8")?;
        match arg.as_str() {
            "--fleet" => all = true,
            "--joints" => joints = true,
            s if s.starts_with('-') => return Err(format!("unknown flag: {s}").into()),
            _ => {
                if !seen.insert(arg.clone()) {
                    return Err(format!("duplicate unit kind: {arg}").into());
                }
                explicit.push(arg);
            }
        }
    }
    if all && !explicit.is_empty() {
        return Err("cannot combine --fleet with explicit unit names".into());
    }
    if !all && explicit.is_empty() {
        return Err("expected --fleet or at least one unit kind".into());
    }
    let names = if all {
        RangeUnitKind::ALL.into_iter().map(|k| format!("{k:?}")).collect()
    } else {
        explicit
    };
    Ok(Cli { dir, all, joints, names })
}

#[cfg(feature = "foundry")]
mod joints {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use voxel::topo::joints::Joints;
    use voxel::unit::UnitBody;

    pub type Retention = [(String, String, u16)];

    fn layer_body(root: &UnitBody, layer: usize) -> Result<&UnitBody, String> {
        if layer == 0 {
            Ok(root)
        } else {
            root.segments
                .get(layer - 1)
                .map(|s| &s.body)
                .ok_or_else(|| format!("frame {layer} out of range"))
        }
    }

    fn occupied(body: &UnitBody, c: [u8; 3]) -> bool {
        c[0] < body.vol.nx
            && c[1] < body.vol.ny
            && c[2] < body.vol.nz
            && body.vol.get(usize::from(c[0]), usize::from(c[1]), usize::from(c[2]))
    }

    pub fn index_plan<'a>(
        name: &str,
        frame_count: usize,
        plan: &'a [(usize, Arc<Joints>)],
        retention_len: usize,
    ) -> Result<Vec<&'a Joints>, String> {
        if retention_len != frame_count {
            return Err(format!("{name}: retention frames {retention_len} != {frame_count}"));
        }
        let mut slots: Vec<Option<&'a Joints>> = vec![None; frame_count];
        for (frame, j) in plan {
            let slot = slots
                .get_mut(*frame)
                .ok_or_else(|| format!("{name}: joint plan frame {frame} out of range"))?;
            if slot.replace(j.as_ref()).is_some() {
                return Err(format!("{name}: duplicate joint plan for frame {frame}"));
            }
        }
        slots
            .into_iter()
            .enumerate()
            .map(|(i, j)| j.ok_or_else(|| format!("{name} frame {i} lacks mechanical joints")))
            .collect()
    }

    pub fn validate_parents(name: &str, parents: &[u8]) -> Result<(), String> {
        let count = parents.len();
        for start in 1..count {
            let mut cur = start;
            for _ in 0..count {
                if cur == 0 {
                    break;
                }
                cur = usize::from(parents[cur]);
            }
            if cur != 0 {
                return Err(format!("{name} frame {start} has cyclic mechanical parent"));
            }
        }
        Ok(())
    }

    pub fn build_frame(
        name: &str,
        root: &UnitBody,
        layer: usize,
        body: &UnitBody,
        j: &Joints,
        member_counts: &[usize],
        occupied_total: usize,
        retention: &Retention,
    ) -> Result<(u8, serde_json::Value), String> {
        let names = j.names();
        if names.is_empty() || names.len() > 255 || member_counts.len() != names.len() {
            return Err(format!("{name} frame {layer}: invalid member table"));
        }
        let mut name_to_idx = BTreeMap::new();
        let mut counts = serde_json::Map::new();
        let mut counted = 0usize;
        for (idx, m) in names.iter().enumerate() {
            if m.is_empty() || name_to_idx.insert(m.as_str(), idx as u8).is_some() {
                return Err(format!("{name} frame {layer}: invalid member name {m:?}"));
            }
            if member_counts[idx] == 0 {
                return Err(format!("{name} frame {layer}: member {m} has zero cells"));
            }
            counted += member_counts[idx];
            counts.insert(m.clone(), serde_json::json!(member_counts[idx]));
        }
        if counted != occupied_total {
            return Err(format!("{name} frame {layer}: sum {counted} != {occupied_total}"));
        }

        let frame_count = root.segments.len() + 1;
        let parent = if layer == 0 {
            if matches!(j.mount_parent, Some(mp) if mp != 0) {
                return Err(format!("{name} frame 0 has non-zero mount_parent"));
            }
            0u8
        } else {
            let p = j.mount_parent.unwrap_or(root.segments[layer - 1].attach.parent);
            if usize::from(p) >= frame_count || usize::from(p) == layer {
                return Err(format!("{name} frame {layer}: invalid mechanical parent {p}"));
            }
            p
        };

        let sockets = j.mount();
        if (layer == 0) != sockets.is_empty() {
            return Err(format!("{name} frame {layer}: invalid socket count {}", sockets.len()));
        }
        let parent_body = layer_body(root, usize::from(parent))?;
        for &(p, q) in sockets {
            if !occupied(parent_body, p) || !occupied(body, q) {
                return Err(format!("{name} frame {layer}: socket ({p:?}, {q:?}) unoccupied"));
            }
        }
        let mount_min = if sockets.is_empty() {
            0u16
        } else {
            let eff = j.mount_min.max(1);
            if usize::from(eff) > sockets.len() {
                return Err(format!("{name} frame {layer}: mount_min {eff} > {}", sockets.len()));
            }
            eff
        };

        let mut pin_groups: BTreeMap<(u8, u8), Vec<([u8; 3], u8)>> = BTreeMap::new();
        for &(lo, axis) in j.pins() {
            if axis >= 3 {
                return Err(format!("{name} frame {layer}: pin axis {axis} invalid"));
            }
            let mut hi = lo;
            hi[usize::from(axis)] = hi[usize::from(axis)]
                .checked_add(1)
                .ok_or_else(|| format!("{name} frame {layer}: pin overflow"))?;
            if !occupied(body, lo) || !occupied(body, hi) {
                return Err(format!("{name} frame {layer}: pin ({lo:?}, {axis}) unoccupied"));
            }
            let (o_lo, o_hi) = (j.owner(lo), j.owner(hi));
            if usize::from(o_lo) >= names.len() || usize::from(o_hi) >= names.len() || o_lo == o_hi
            {
                return Err(format!("{name} frame {layer}: pin owners ({o_lo}, {o_hi}) invalid"));
            }
            pin_groups.entry((o_lo.min(o_hi), o_lo.max(o_hi))).or_default().push((lo, axis));
        }

        let mut retention_map: BTreeMap<(u8, u8), (u8, u8, u16)> = BTreeMap::new();
        for (p_name, c_name, hold) in retention {
            let &p = name_to_idx
                .get(p_name.as_str())
                .ok_or_else(|| format!("{name} frame {layer}: retention parent {p_name} missing"))?;
            let &c = name_to_idx
                .get(c_name.as_str())
                .ok_or_else(|| format!("{name} frame {layer}: retention child {c_name} missing"))?;
            if p == c || *hold == 0 {
                return Err(format!("{name} frame {layer}: invalid retention ({p_name}, {c_name})"));
            }
            if retention_map.insert((p.min(c), p.max(c)), (p, c, *hold)).is_some() {
                return Err(format!("{name} frame {layer}: duplicate retention ({p_name}, {c_name})"));
            }
        }
        for (&key, &(p, c, hold)) in &retention_map {
            let pins = pin_groups.get(&key).ok_or_else(|| {
                format!(
                    "{name} frame {layer}: retention ({}, {}, {hold}) has no pins",
                    names[usize::from(p)],
                    names[usize::from(c)]
                )
            })?;
            if usize::from(hold) > pins.len() {
                return Err(format!("{name} frame {layer}: hold {hold} > {} pins", pins.len()));
            }
        }

        let links: Vec<_> = pin_groups
            .into_iter()
            .map(|(key, pins)| {
                let (a, b, hold) = retention_map.get(&key).copied().unwrap_or((key.0, key.1, 1));
                serde_json::json!({
                    "a": names[usize::from(a)],
                    "b": names[usize::from(b)],
                    "pins": pins,
                    "hold": hold,
                })
            })
            .collect();

        Ok((
            parent,
            serde_json::json!({
                "frame": layer,
                "mm": body.mm,
                "parent": parent,
                "names": names,
                "counts": counts,
                "links": links,
                "sockets": sockets,
                "mount_min": mount_min,
                "release_base": j.release_base,
            }),
        ))
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = parse_cli()?;
    #[cfg(not(feature = "foundry"))]
    if cli.joints {
        return Err("--joints requires building with --features foundry".into());
    }
    std::fs::create_dir_all(&cli.dir)?;
    #[cfg(feature = "foundry")]
    let mut attachments = std::collections::BTreeMap::<String, Vec<serde_json::Value>>::new();

    // The full roster also includes the GLB-native machines. Keep individual
    // names for existing offline gallery jobs.
    for name in cli.names {
        let kind = RangeUnitKind::ALL
            .into_iter()
            .find(|k| format!("{k:?}") == name)
            .ok_or_else(|| format!("unknown unit kind: {name}"))?;

        #[cfg(feature = "foundry")]
        let foundry_data = if cli.joints {
            match sim_core::blast::foundry::export_joints(kind) {
                Some(data) => Some(data),
                None if cli.all => None,
                None => return Err(format!("{name}: not registered in foundry catalog").into()),
            }
        } else {
            None
        };
        #[cfg(feature = "foundry")]
        let stock_unit = foundry_data.is_none().then(|| RangeUnit::of_kind(kind, [0; 3]));
        #[cfg(not(feature = "foundry"))]
        let stock_unit = Some(RangeUnit::of_kind(kind, [0; 3]));

        #[cfg(feature = "foundry")]
        let root = match &foundry_data {
            Some((template, _, _)) => template.as_ref(),
            None => &stock_unit.as_ref().unwrap().body,
        };
        #[cfg(not(feature = "foundry"))]
        let root = &stock_unit.as_ref().unwrap().body;

        #[cfg(feature = "foundry")]
        let layer_joints = match &foundry_data {
            Some((_, plan, retention)) => Some((
                joints::index_plan(&name, root.segments.len() + 1, plan, retention.len())?,
                retention.as_slice(),
            )),
            None => None,
        };
        #[cfg(feature = "foundry")]
        let export_joints = layer_joints.is_some();
        #[cfg(not(feature = "foundry"))]
        let export_joints = false;

        let write_roles = cli.all || export_joints;
        let frames = model::segment_frames(root, 1.0 / f32::from(root.mm));
        let mut out = BufWriter::new(std::fs::File::create(cli.dir.join(format!("{name}.bin")))?);
        let (mut parts, mut protected, mut roles) = (Vec::new(), Vec::new(), Vec::new());
        #[cfg(feature = "foundry")]
        let (mut members, mut frame_attachments, mut mech_parents) =
            (Vec::new(), Vec::new(), Vec::new());
        let mut expected_voxels = 0usize;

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
            expected_voxels = expected_voxels
                .checked_add(size[0] * size[1] * size[2])
                .ok_or("voxel count overflow")?;
            let scale = f32::from(body.mm) / f32::from(root.mm);
            let origin = pos - rot * Vec3::from(pivot) * scale;
            let axes = [Vec3::X, Vec3::Y, Vec3::Z].map(|v| (rot * v * scale).to_array());
            let parent = if layer == 0 { 0 } else { root.segments[layer - 1].attach.parent };
            parts.push(serde_json::json!({"size":size,"split":body.turret_y,"mm":body.mm,"origin":origin.to_array(),"axes":axes,"parent":parent}));

            #[cfg(feature = "foundry")]
            let frame_j = layer_joints.as_ref().map(|(p, r)| (p[layer], r[layer].as_slice()));
            #[cfg(feature = "foundry")]
            let mut occupied_total = 0usize;
            #[cfg(feature = "foundry")]
            let mut member_counts = vec![0usize; frame_j.map_or(0, |(j, _)| j.names().len())];

            for z in 0..size[2] {
                for y in 0..size[1] {
                    for x in 0..size[0] {
                        let occupied = body.vol.get(x, y, z);
                        let finish = if occupied {
                            look::finish_of(body.finish_at(x, y, z), body.part_at(x, y, z)) as u8
                                + 1
                        } else {
                            0
                        };
                        if write_roles {
                            roles.push(if finish == 0 {
                                0
                            } else {
                                body.part_at(x, y, z) as u8 + 1
                            });
                        }
                        #[cfg(feature = "foundry")]
                        if let Some((j, _)) = frame_j {
                            if occupied {
                                occupied_total += 1;
                                let owner = j.owner([x as u8, y as u8, z as u8]);
                                let idx = usize::from(owner);
                                if idx >= member_counts.len() {
                                    return Err(format!(
                                        "{name} frame {layer}: owner {owner} out of range"
                                    )
                                    .into());
                                }
                                member_counts[idx] += 1;
                                members.push(owner);
                            } else {
                                members.push(0);
                            }
                        }
                        protected.push(u8::from(
                            finish != 0 && body.part_at(x, y, z) != voxel::Part::Armour,
                        ));
                        out.write_all(&[finish])?;
                    }
                }
            }

            #[cfg(feature = "foundry")]
            if let Some((j, ret)) = frame_j {
                let (mp, meta) = joints::build_frame(
                    &name,
                    root,
                    layer,
                    body,
                    j,
                    &member_counts,
                    occupied_total,
                    ret,
                )?;
                mech_parents.push(mp);
                frame_attachments.push(meta);
            }
        }

        out.flush()?;
        std::fs::write(cli.dir.join(format!("{name}.locked")), protected)?;
        if write_roles {
            if roles.len() != expected_voxels {
                return Err(format!("{name}: roles length {} != {expected_voxels}", roles.len()).into());
            }
            std::fs::write(cli.dir.join(format!("{name}.roles")), roles)?;
        }
        #[cfg(feature = "foundry")]
        if export_joints {
            joints::validate_parents(&name, &mech_parents)?;
            if members.len() != expected_voxels {
                return Err(format!("{name}: members length {} != {expected_voxels}", members.len()).into());
            }
            std::fs::write(cli.dir.join(format!("{name}.members")), members)?;
            attachments.insert(name.clone(), frame_attachments);
        }
        std::fs::write(
            dir_path(&cli.dir, &name, "json"),
            serde_json::to_vec(&parts)?,
        )?;
        println!("{name}: {} volumes, {} mm", parts.len(), root.mm);
    }

    #[cfg(feature = "foundry")]
    if cli.joints {
        std::fs::write(
            cli.dir.join("attachments.json"),
            serde_json::to_vec(&attachments)?,
        )?;
    }
    Ok(())
}

fn dir_path(dir: &std::path::Path, name: &str, ext: &str) -> std::path::PathBuf {
    dir.join(format!("{name}.{ext}"))
}
