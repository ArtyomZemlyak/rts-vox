//! CPU-only preflight validator for arbitrary exported Foundry model folders.

#[cfg(not(feature = "foundry"))]
fn main() -> std::process::ExitCode {
    eprintln!("foundry-check requires --features foundry");
    std::process::ExitCode::FAILURE
}

#[cfg(feature = "foundry")]
fn main() -> std::process::ExitCode {
    real::run()
}

#[cfg(feature = "foundry")]
mod real {
    use bevy::prelude::{Quat, Vec3};
    use modding::range::RangeUnitKind;
    use render::model::{self, polygon::foundry as vxm};
    use sim_core::blast::foundry as sim;
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use voxel::topo::unit::CoreBufs;
    use voxel::unit::Part;

    pub fn run() -> ExitCode {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let Some(folder) = args.first().map(PathBuf::from).filter(|p| p.is_dir()) else {
            eprintln!("usage: foundry-check <existing-folder> [exactKind ...]");
            return ExitCode::FAILURE;
        };
        let targets = match discover(&folder, &args[1..]) {
            Ok(t) if !t.is_empty() => t,
            Ok(_) => {
                eprintln!("error: no foundry models in {}", folder.display());
                return ExitCode::FAILURE;
            }
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        };
        let ok_n = targets
            .iter()
            .filter(|(n, k, d)| check_one(n, *k, d))
            .count();
        let fail_n = targets.len() - ok_n;
        println!(
            "checked {} kind(s): {ok_n} ok, {fail_n} failed",
            targets.len()
        );
        if fail_n == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }

    fn discover(
        folder: &Path,
        exact: &[String],
    ) -> Result<Vec<(String, Option<RangeUnitKind>, PathBuf)>, String> {
        let kind_of = |n: &str| {
            RangeUnitKind::ALL
                .into_iter()
                .find(|k| format!("{k:?}") == n)
        };
        let base = folder.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if !exact.is_empty() {
            return Ok(exact
                .iter()
                .map(|n| {
                    let sub = folder.join(n);
                    (
                        n.clone(),
                        kind_of(n),
                        if !sub.is_dir() && base == n.as_str() {
                            folder.to_path_buf()
                        } else {
                            sub
                        },
                    )
                })
                .collect());
        }
        if folder.join("body.json").exists() || folder.join("model.vxm").exists() {
            return Ok(vec![(
                base.to_string(),
                kind_of(base),
                folder.to_path_buf(),
            )]);
        }
        let mut dirs: Vec<_> = std::fs::read_dir(folder)
            .map_err(|e| format!("read {}: {e}", folder.display()))?
            .filter_map(|e| {
                e.ok().and_then(|e| {
                    e.path()
                        .is_dir()
                        .then(|| (e.file_name().to_string_lossy().into_owned(), e.path()))
                })
            })
            .collect();
        dirs.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(dirs
            .into_iter()
            .filter_map(|(n, p)| {
                let k = kind_of(&n);
                (k.is_some() || p.join("body.json").exists() || p.join("model.vxm").exists())
                    .then_some((n, k, p))
            })
            .collect())
    }

    fn check_one(name: &str, kind: Option<RangeUnitKind>, dir: &Path) -> bool {
        let mut probs = Vec::new();
        let mut summary = String::from("body=ERR");
        if kind.is_none() {
            probs.push(format!("unknown RangeUnitKind '{name}'"));
        }
        if !dir.is_dir() {
            probs.push(format!("missing directory {}", dir.display()));
        }
        if let (Some(k), true) = (kind, dir.is_dir()) {
            let raw_body = std::fs::read_to_string(dir.join("body.json"))
                .map_err(|e| probs.push(format!("{name}: body.json: {e}")))
                .ok();
            let raw_vxm = std::fs::read(dir.join("model.vxm"))
                .map_err(|e| probs.push(format!("{name}: model.vxm: {e}")))
                .ok();
            if let Some(root) =
                raw_body.and_then(|raw| sim::preflight(k, &raw).map_err(|e| probs.push(e)).ok())
            {
                let st = root.status(&mut CoreBufs::new());
                if !st.alive {
                    probs.push(format!("{k:?}: frame 0: core dead with bound joints"));
                }
                if st.detached > 0 {
                    probs.push(format!(
                        "{k:?}: frame 0: {} detached cells with bound joints",
                        st.detached
                    ));
                }
                let frames = model::segment_frames(&root, 1.0 / f32::from(root.mm));
                let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
                let [cx, cy, cz, s] =
                    [root.core.0, root.core.1, root.core.2, root.core_size].map(usize::from);
                let (
                    mut cells,
                    mut core_ok,
                    mut core_all,
                    mut members,
                    mut pins,
                    mut mounts,
                    mut gears,
                    mut barrels,
                ) = (0, 0, 0, 0, 0, 0, 0, 0);
                for f in 0..=root.segments.len() {
                    let (part, pivot, pos, rot) = if f == 0 {
                        (&root, model::root_centre(&root), Vec3::ZERO, Quat::IDENTITY)
                    } else {
                        let (seg, tf) = (&root.segments[f - 1], frames[f - 1]);
                        (&seg.body, model::pivot_centre(&seg.attach), tf.pos, tf.rot)
                    };
                    cells += part.solid_count() as usize;
                    barrels += part.weapon_paths().len();
                    if let Some(j) = part.joints.as_deref() {
                        (members, pins, mounts, gears) = (
                            members + j.names().len(),
                            pins + j.pins().len(),
                            mounts + j.mount().len(),
                            gears + j.drive().len(),
                        );
                        if f > 0 && !j.mount().is_empty() {
                            let c = j.mount_parent.unwrap_or(root.segments[f - 1].attach.parent);
                            if let Some(pb) = if c == 0 {
                                Some(&root)
                            } else {
                                root.segments.get(usize::from(c) - 1).map(|s| &s.body)
                            } {
                                if usize::from(j.mount_min) > j.mount().len() {
                                    probs.push(format!(
                                        "{k:?}: frame {f}: mount_min {} > mounts {}",
                                        j.mount_min,
                                        j.mount().len()
                                    ));
                                }
                                if let Some(&(mp, _)) = j.mount().iter().find(|&&(p, _)| {
                                    p[0] >= pb.vol.nx
                                        || p[1] >= pb.vol.ny
                                        || p[2] >= pb.vol.nz
                                        || !pb.vol.get(
                                            usize::from(p[0]),
                                            usize::from(p[1]),
                                            usize::from(p[2]),
                                        )
                                }) {
                                    probs.push(format!(
                                        "{k:?}: frame {f}: mount parent {mp:?} empty in frame {c}"
                                    ));
                                }
                            } else {
                                probs.push(format!("{k:?}: frame {f}: invalid mount carrier {c}"));
                            }
                        }
                    }
                    let sc = f32::from(part.mm) / f32::from(root.mm);
                    let org = pos - rot * Vec3::from(pivot) * sc;
                    let (ax, ay, az) = (rot * Vec3::X * sc, rot * Vec3::Y * sc, rot * Vec3::Z * sc);
                    let half = (ax.abs() + ay.abs() + az.abs()) * 0.5;
                    for z in 0..usize::from(part.vol.nz) {
                        for y in 0..usize::from(part.vol.ny) {
                            for x in 0..usize::from(part.vol.nx) {
                                if !part.vol.get(x, y, z) {
                                    continue;
                                }
                                if f == 0 && part.part_at(x, y, z) == Part::Core {
                                    core_all += 1;
                                    if (cx..cx + s).contains(&x)
                                        && (cy..cy + s).contains(&y)
                                        && (cz..cz + s).contains(&z)
                                    {
                                        core_ok += 1;
                                    }
                                }
                                let c = org
                                    + ax * (x as f32 + 0.5)
                                    + ay * (y as f32 + 0.5)
                                    + az * (z as f32 + 0.5);
                                lo = lo.min(c - half);
                                hi = hi.max(c + half);
                            }
                        }
                    }
                }
                if core_ok != s * s * s {
                    probs.push(format!(
                        "{k:?}: frame 0: core occupancy {core_ok}/{}",
                        s * s * s
                    ));
                }
                let vxm_txt = match raw_vxm.as_deref() {
                    Some(b) => match vxm::verify(k, &root, b) {
                        Ok(r) => format!(
                            "{}f/{}c/{}s/{}p/{}b",
                            r.frames,
                            r.cells,
                            r.solids,
                            r.portions,
                            b.len()
                        ),
                        Err(e) => {
                            probs.push(e);
                            String::from("ERR")
                        }
                    },
                    None => String::from("MISSING"),
                };
                let (lo, hi) = (
                    (lo * f32::from(root.mm) * 0.001).to_array(),
                    (hi * f32::from(root.mm) * 0.001).to_array(),
                );
                let yn = |v: bool| if v { '+' } else { '-' };
                summary = format!(
                    "frames={} cells={cells} mm={} split={} legs={} barrels={barrels} members={members} pins={pins} mounts={mounts} gears={gears} | status=A{}E{}W{}S{} att={} det={} core={core_ok}/{}({core_all}) | aabb=[{:.2}..{:.2},{:.2}..{:.2},{:.2}..{:.2}]m size={:.2}x{:.2}x{:.2}m | vxm={vxm_txt}",
                    1 + root.segments.len(), root.mm, root.turret_y, root.legs.len(),
                    yn(st.alive), yn(st.engine), yn(st.weapon), yn(st.sensor), st.attached, st.detached, s * s * s,
                    lo[0], hi[0], lo[1], hi[1], lo[2], hi[2], hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2],
                );
            }
        }
        let ok = probs.is_empty();
        println!("{} {name}: {summary}", if ok { "OK" } else { "FAIL" });
        for p in &probs {
            println!("  - {p}");
        }
        ok
    }
}
