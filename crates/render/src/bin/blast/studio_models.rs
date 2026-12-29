//! --studio-models DIR. Select by the physical template, never by a path
//! supplied in the layout, and never by the first available Tank/Base mesh.
use super::{laboratory::replay_digest::sha256, unit_names};
use modding::range::RangeUnitKind::{self, Base, Tank};
use render::model::polygon::studio_set::{self, Candidate, Slot};
use sim_core::blast::BlastRange;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};
use voxel::unit::UnitBody;

const MAX_STATS: usize = 64 * 1024;

fn fail(message: impl std::fmt::Display) -> ! {
    eprintln!("--studio-models: {message}");
    std::process::exit(2)
}

pub(super) fn parse_arg(args: &[String], i: &mut usize, dir: &mut Option<PathBuf>) {
    *i += 1;
    let Some(value) = args.get(*i).filter(|s| !s.is_empty() && !s.starts_with("--")) else {
        fail("expected a package directory");
    };
    if dir.replace(PathBuf::from(value)).is_some() {
        fail("specify only one package directory");
    }
}

pub(super) fn check_args(single: bool, directory: Option<&Path>) {
    if single && directory.is_some() {
        fail("choose either --studio or --studio-models");
    }
}

pub(super) fn preload(sim: &BlastRange, directory: Option<&Path>, polygon_models: bool) {
    let Some(directory) = directory else { return };
    if !polygon_models {
        fail("incompatible with RTS_VOX_MODEL=voxels");
    }
    if let Err(message) = load(sim, directory) { fail(message); }
}

fn digest(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(64);
    for byte in sha256(data) {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
struct Grid {
    kind: RangeUnitKind,
    mm: u16,
    split: u8,
    size: [u8; 3],
    digest: String,
}

impl Grid {
    fn read(kind: RangeUnitKind, body: &UnitBody) -> Result<Self, &'static str> {
        let v = &body.vol;
        if !matches!(body.mm, 100 | 200) || !body.segments.is_empty()
            || body.turret_y >= v.ny
            || !studio_set::slots().any(|s| s.kind == kind && s.accepts_split(body.turret_y))
        {
            return Err("expected a single Studio body with a registered bearing and pitch");
        }
        let size = [v.nx, v.ny, v.nz];
        let [nx, ny, nz] = size.map(usize::from);
        let mut cells = Vec::with_capacity(nx * ny * nz);
        // Same ordering and inherited finishes as asset_studio_cuboids.volume_of.
        // Yaw belongs to the unit pose and never permutes grid coordinates.
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    cells.push(if v.get(x, y, z) {
                        (body.finish_at(x, y, z) << 4) | (body.part_at(x, y, z) as u8 + 1)
                    } else { 0 });
                }
            }
        }
        Ok(Self { kind, mm: body.mm, split: body.turret_y, size, digest: digest(&cells) })
    }
}

#[derive(serde::Deserialize)]
struct Stats {
    schema: String,
    id: String,
    variant: String,
    scale: u16,
    kind: String,
    mm: u16,
    split: u8,
    size: [u8; 3],
    grid_sha256: String,
    vxm_sha256: String,
}

struct Manifest {
    slot: Slot,
    grid: Grid,
    vxm: String,
}

impl Manifest {
    fn parse(slot: Slot, raw: &[u8]) -> Result<Self, String> {
        let s: Stats = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
        let is_sha = |v: &str| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit());
        if s.schema != "studio-body/1" || s.id != slot.id || s.variant != slot.variant
            || s.scale != slot.scale || s.mm != 100 * slot.scale
            || !slot.accepts_split(s.split) || s.split >= s.size[1]
            || !matches!((slot.kind, s.kind.as_str()), (Tank, "Tank") | (Base, "Base"))
            || s.size.contains(&0) || !is_sha(&s.grid_sha256) || !is_sha(&s.vxm_sha256)
        {
            return Err("inconsistent Studio body manifest".into());
        }
        Ok(Self {
            slot,
            grid: Grid {
                kind: slot.kind,
                mm: s.mm,
                split: s.split,
                size: s.size,
                digest: s.grid_sha256.to_ascii_lowercase(),
            },
            vxm: s.vxm_sha256.to_ascii_lowercase(),
        })
    }

    fn verify(&self, path: PathBuf, raw: Box<[u8]>) -> Result<Candidate, &'static str> {
        if digest(&raw) != self.vxm { return Err("VXM2 SHA-256 mismatch"); }
        if raw.get(8) != Some(&self.grid.split) {
            return Err("VXM2 bearing disagrees with stats.json");
        }
        Candidate::parse(self.slot, path, raw)
    }
}

// All names below the explicit root are literals from the compiled allowlist.
// Reject a package symlink escaping that root and cap even a growing file.
fn read_file(root: &Path, path: &Path, limit: usize) -> Result<(PathBuf, Box<[u8]>), String> {
    let error = |err: std::io::Error| format!("{}: {err}", path.display());
    let real = path.canonicalize().map_err(error)?;
    if !real.starts_with(root) || !real.is_file() {
        return Err(format!("not a regular file under package root: {}", path.display()));
    }
    let file = File::open(&real).map_err(error)?;
    let len = file.metadata().map_err(error)?.len();
    if len == 0 || len > limit as u64 {
        return Err(format!("invalid file size: {}", path.display()));
    }
    let mut data = Vec::with_capacity(len as usize);
    file.take(limit as u64 + 1).read_to_end(&mut data).map_err(error)?;
    if data.len() != len as usize {
        return Err(format!("file changed during read: {}", path.display()));
    }
    Ok((real, data.into_boxed_slice()))
}

fn folder(root: &Path, s: Slot) -> PathBuf {
    root.join(s.id).join(s.variant).join(s.scale.to_string())
}

fn select(manifests: &[Manifest], grid: &Grid) -> Result<usize, &'static str> {
    let mut matches = manifests.iter().enumerate().filter(|(_, m)| m.grid == *grid);
    let Some((n, _)) = matches.next() else {
        if manifests.iter().any(|m| m.grid.kind == grid.kind && m.grid.mm == grid.mm
            && m.grid.size == grid.size && m.grid.digest == grid.digest)
        {
            return Err("Studio bearing mismatch: pair the layout and models from the same export");
        }
        return Err("no matching Studio model");
    };
    if matches.next().is_some() { return Err("ambiguous Studio grid"); }
    Ok(n)
}

fn load(sim: &BlastRange, directory: &Path) -> Result<(), String> {
    let root = directory.canonicalize().map_err(|e| format!("{}: {e}", directory.display()))?;
    if !root.is_dir() { return Err(format!("not a directory: {}", root.display())); }

    // unit_body_refs often shares an Arc across many copies and rotations.
    // Hash each distinct class/template just once.
    let mut requests = Vec::new();
    let mut units = Vec::new();
    let mut unique = std::collections::BTreeMap::new();
    for (id, unit) in sim.units.iter().enumerate() {
        if !matches!(unit.kind, Tank | Base) { continue; }
        let Some(def) = sim.layout.as_ref().and_then(|r| r.unit_body(id)) else { continue };
        if !def.micro.is_empty() { continue; }
        let src = unit.authored_template().ok_or_else(|| format!("unit {id}: missing template"))?;
        #[cfg(feature = "foundry")]
        if sim_core::blast::foundry::kind_of(src).is_some() { continue; }
        let key = (unit.kind.index(), Arc::as_ptr(src));
        let request = match unique.entry(key) {
            std::collections::btree_map::Entry::Occupied(e) => *e.get(),
            std::collections::btree_map::Entry::Vacant(e) => {
                let grid = Grid::read(unit.kind, src).map_err(|e| format!("unit {id}: {e}"))?;
                let n = requests.len();
                requests.push((id, src, grid));
                e.insert(n);
                n
            }
        };
        units.push((id, request));
    }
    if requests.is_empty() {
        eprintln!("STUDIO_MODELS packs=0 units=0");
        return Ok(());
    }

    let mut manifests = Vec::new();
    for slot in studio_set::slots() {
        if !requests.iter().any(|(_, _, g)| g.kind == slot.kind && g.mm == 100 * slot.scale) {
            continue;
        }
        let path = folder(&root, slot).join("stats.json");
        if !path.try_exists().map_err(|e| format!("{}: {e}", path.display()))? { continue; }
        let (_, raw) = read_file(&root, &path, MAX_STATS)?;
        manifests.push(Manifest::parse(slot, &raw).map_err(|e| format!("{}: {e}", path.display()))?);
    }

    let mut batch: Vec<Candidate> = Vec::new();
    let mut expected = Vec::new();
    for (id, src, grid) in requests {
        let index = select(&manifests, &grid).map_err(|e| format!("unit {id}: {e} for {grid:?}"))?;
        let manifest = &manifests[index];
        let slot = manifest.slot;
        let entry = if let Some(n) = batch.iter().position(|c| c.index() == slot.index()) {
            n
        } else {
            let path = folder(&root, slot).join("model.vxm");
            let (real, raw) = read_file(&root, &path, studio_set::MAX_FILE_BYTES)?;
            let candidate = manifest.verify(real, raw)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            batch.push(candidate);
            batch.len() - 1
        };
        if !batch[entry].matches(src) {
            return Err(format!("unit {id}: VXM2 disagrees with the physical template"));
        }
        expected.push(slot.index());
    }
    let count = batch.len();
    studio_set::install(batch)?;
    for &(id, request) in &units {
        let index = expected[request];
        if unit_names::picture(sim, id).map(|p| p.catalog_index()) != Some(index) {
            return Err(format!("unit {id}: Studio catalog binding failed for pack {index}"));
        }
    }
    for slot in studio_set::installed() {
        eprintln!("STUDIO_MODELS pack={} id={} variant={} scale={}",
            slot.index(), slot.id, slot.variant, slot.scale);
    }
    eprintln!("STUDIO_MODELS packs={count} units={}", units.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel::unit::{Part, FINISH_ENERGY, FINISH_GUN, FINISH_PLATE};

    fn body(mm: u16) -> UnitBody {
        let mut b = UnitBody::new_scaled(3, 2, 2, 1, mm);
        for (x, y, z, part, finish) in [
            (1, 0, 0, Part::Armour, FINISH_PLATE),
            (0, 1, 0, Part::Weapon, FINISH_GUN),
            (2, 0, 1, Part::Sensor, FINISH_ENERGY),
        ] {
            b.set(x, y, z, part);
            b.set_finish(x, y, z, finish);
        }
        b
    }

    fn stats(slot: Slot, grid: &Grid) -> serde_json::Value {
        serde_json::json!({
            "schema": "studio-body/1", "id": slot.id, "variant": slot.variant,
            "kind": "Tank", "scale": slot.scale, "mm": grid.mm, "split": grid.split,
            "size": grid.size, "grid_sha256": grid.digest, "vxm_sha256": digest(b"example"),
            "extra_generator_metrics": [13, 42]
        })
    }

    #[test]
    fn ordered_grid_includes_role_finish_empty_cells_pitch_and_kind() {
        let mut b = body(100);
        let key = Grid::read(Tank, &b).unwrap();
        assert_eq!(key.digest, digest(&[0, 0x11, 0, 0x24, 0, 0, 0, 0, 0x75, 0, 0, 0]));
        assert_ne!(key, Grid::read(Tank, &body(200)).unwrap());
        assert_ne!(key, Grid::read(Base, &b).unwrap());
        b.set_finish(1, 0, 0, FINISH_GUN);
        assert_ne!(key, Grid::read(Tank, &b).unwrap());
        b.turret_y = 1;
        assert!(Grid::read(Tank, &b).is_err());
        assert!(Grid::read(Tank, &body(250)).is_err());
    }

    #[test]
    fn a_matching_grid_digest_cannot_switch_the_turret_drive() {
        for s in studio_set::slots().filter(|s| s.kind == Tank) {
            let mut b = UnitBody::new_scaled(28, 20, 16, 3, 100 * s.scale);
            let rigid = Grid::read(Tank, &b).unwrap();
            b.turret_y = if s.id == "ranger" { 12 } else { 10 };
            assert!(Grid::read(Base, &b).is_err());
            let driven = Grid::read(Tank, &b).unwrap();
            assert_eq!(rigid.digest, driven.digest);
            assert_ne!(rigid, driven);
            let entry = |g| Manifest::parse(s, stats(s, g).to_string().as_bytes()).unwrap();
            let pair = [entry(&rigid), entry(&driven)];
            assert_eq!(select(&pair, &rigid), Ok(0));
            assert_eq!(select(&pair, &driven), Ok(1));
            assert!(select(&pair[..1], &driven).unwrap_err().contains("bearing"));
            assert!(select(&pair[1..], &rigid).unwrap_err().contains("bearing"));
            let mut wrong = stats(s, &driven);
            wrong["split"] = (if s.id == "ranger" { 10 } else { 12 }).into();
            assert!(Manifest::parse(s, wrong.to_string().as_bytes()).is_err());
            let bytes = b"VXM2\x03\x01\x64\x00\x00\x01";
            let mut entry = entry(&driven);
            entry.vxm = digest(bytes);
            assert!(matches!(entry.verify(PathBuf::new(), bytes[..].into()),
                Err("VXM2 bearing disagrees with stats.json")));
        }
    }

    #[test]
    fn same_kind_selects_exact_variant_or_rejects_ambiguity() {
        let default = studio_set::slots().next().unwrap();
        let energy = studio_set::slots().nth(2).unwrap();
        let key = Grid::read(Tank, &body(100)).unwrap();
        let mut second = body(100);
        second.set_finish(0, 1, 0, FINISH_ENERGY);
        let energy_key = Grid::read(Tank, &second).unwrap();
        let entry = |s, g| Manifest::parse(s, stats(s, g).to_string().as_bytes()).unwrap();
        let mut all = vec![entry(default, &key), entry(energy, &energy_key)];
        assert_eq!(select(&all, &key), Ok(0));
        assert_eq!(select(&all, &energy_key), Ok(1));
        assert!(select(&all, &Grid::read(Tank, &body(200)).unwrap()).is_err());
        all[1] = entry(energy, &key);
        assert!(select(&all, &key).is_err());
    }

    #[test]
    fn manifest_cannot_redirect_a_slot_or_pass_a_corrupt_pack() {
        let s = studio_set::slots().next().unwrap();
        let key = Grid::read(Tank, &body(100)).unwrap();
        let raw = stats(s, &key);
        let manifest = Manifest::parse(s, raw.to_string().as_bytes()).unwrap();
        assert!(matches!(manifest.verify(PathBuf::new(), b"changed"[..].into()),
            Err("VXM2 SHA-256 mismatch")));
        assert!(manifest.verify(PathBuf::new(), b"example"[..].into()).is_err());
        for (field, bad) in [
            ("schema", "studio-body/2"), ("id", "../ranger"), ("variant", "energy"),
            ("kind", "Base"), ("vxm_sha256", "00"), ("grid_sha256", "zz"),
        ] {
            let mut v = raw.clone();
            v[field] = bad.into();
            assert!(Manifest::parse(s, v.to_string().as_bytes()).is_err(), "{field}");
        }
        for (field, n) in [("mm", 200), ("scale", 2), ("split", 1)] {
            let mut v = raw.clone();
            v[field] = n.into();
            assert!(Manifest::parse(s, v.to_string().as_bytes()).is_err(), "{field}");
        }
        assert!(Manifest::parse(s, b"{").is_err());
    }

    #[test]
    fn reads_are_bounded_and_stay_below_root() {
        let here = std::env::current_exe().unwrap().canonicalize().unwrap();
        let root = here.parent().unwrap();
        assert!(read_file(root, &here, 1).is_err());
        assert!(read_file(root, root, MAX_STATS).is_err());
        assert!(read_file(&root.join("other"), &here, MAX_STATS).is_err());
    }

    // Run in its own test process with the generated models and a layout
    // containing ranger/default and ranger/energy. No GPU or render loop.
    #[test]
    #[ignore = "requires generated Studio assets and a paired RON scene"]
    fn generated_pair_keeps_pbr_shell_and_breaks_into_cuts() {
        use super::super::{config, model_atlas::{PbrMaterialBank, PbrState, StudioMaps}};
        use bevy::prelude::{Assets, Image, StandardMaterial};
        use render::model::pbr_cut::Surface;
        let root = PathBuf::from(std::env::var_os("RTS_VOX_STUDIO_TEST_MODELS").unwrap());
        let scene = std::env::var_os("RTS_VOX_STUDIO_TEST_LAYOUT").unwrap();
        let ron = std::fs::read_to_string(scene).unwrap();
        let layout = modding::range::RangeLayout::from_ron(&ron).unwrap();
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        load(&sim, &root).unwrap();
        let mut maps = StudioMaps::scene(&sim, None);
        let mut bank = PbrMaterialBank::default();
        bank.hardware_bc = true;
        let mut images = Assets::<Image>::default();
        let mut mats = Assets::<StandardMaterial>::default();
        maps.finish(&mut bank, &mut images, &mut mats);
        let mut variants = std::collections::BTreeSet::new();
        for (id, u) in sim.units.iter().enumerate() {
            let Some(pack) = unit_names::picture(&sim, id) else { continue };
            let Some(slot) = studio_set::installed().find(|s| s.index() == pack.catalog_index())
                else { continue };
            let src = u.authored_template().unwrap();
            assert!(pack.matches(src));
            assert_eq!(src.mm, 100 * slot.scale);
            if slot.id == "ranger" { variants.insert(slot.variant); }
            let shell = Surface::Shell(pack.catalog_index());
            let live = bank.surface(shell, PbrState::Powered, &mut images, &mut mats).unwrap();
            let material = mats.get(&live).unwrap();
            assert!(material.base_color_texture.is_some() && material.normal_map_texture.is_some()
                && material.metallic_roughness_texture.is_some() && material.emissive_texture.is_some());
            let burned = bank.surface(shell, PbrState::Burned, &mut images, &mut mats).unwrap();
            assert_ne!(live, burned);
            let v = &src.vol;
            let mut hit = None;
            'find: for z in 0..v.nz {
                for y in 0..v.ny {
                    for x in 1..v.nx {
                        let full = |x| v.get(usize::from(x), usize::from(y), usize::from(z));
                        if full(x - 1) && full(x) { hit = Some([x, y, z]); break 'find; }
                    }
                }
            }
            let hit = hit.unwrap();
            let draw = |gone| pack.pbr_surfaces(None, [0.; 3], [1.; 3],
                |p| Some(p) != gone, |_| 0., None)
                .map(|(surface, mesh)| (surface, mesh.idx.len())).collect::<Vec<_>>();
            let intact = draw(None);
            assert_eq!(intact.len(), 1);
            assert_eq!(intact[0].0, shell);
            assert!(intact[0].1 > 0);
            let damaged = draw(Some(hit));
            assert!(damaged.iter().any(|&(s, n)| s == shell && n > 0));
            assert!(damaged.iter().any(|&(s, n)| s == Surface::Cut && n > 0));
            if src.turret_y > 0 {
                // Match the separate per-frame draw calls. A missing layer is
                // not a breach, and clipping the muzzle must spare the hull.
                let path = u.weapon_path(0).unwrap();
                let lost = [path.max[0] - 2, path.min[1], path.min[2]];
                assert!(lost[1] >= src.turret_y);
                let piece = |upper: bool, removed| {
                    pack.pbr_surfaces(None, [0.; 3], [1.; 3],
                        |p| (p[1] >= src.turret_y) == upper && Some(p) != removed,
                        |_| 0., None).collect::<Vec<_>>()
                };
                let lower = piece(false, None);
                let turret = piece(true, None);
                let split = f32::from(src.turret_y);
                assert_eq!((lower.len(), turret.len()), (1, 1));
                assert_eq!((lower[0].0, turret[0].0), (shell, shell));
                assert_eq!(lower[0].1.idx.len() + turret[0].1.idx.len(), intact[0].1);
                assert!(lower[0].1.pos.iter().all(|p| p[1] < split));
                assert!(turret[0].1.pos.iter().all(|p| p[1] > split));
                let centre = |i: usize| (f32::from(path.min[i])+f32::from(path.max[i])) * 0.5;
                let rim = turret[0].1.pos.iter().filter(|p| p[0] == f32::from(path.max[0]));
                let mut radius = [f32::MAX, 0.0];
                for p in rim {
                    let d = (p[1] - centre(1)).hypot(p[2] - centre(2));
                    radius = [radius[0].min(d), radius[1].max(d)];
                }
                assert!(0.25 < radius[0] && radius[0] < radius[1] && radius[1] < 1.);
                let clipped = piece(true, Some(lost));
                assert!(clipped.iter().any(|(s, m)| *s == Surface::Cut && !m.idx.is_empty()));
                assert!(clipped.iter().any(|(s, m)| *s == shell && !m.idx.is_empty()));
                let unchanged = piece(false, Some(lost));
                assert_eq!(unchanged.len(), 1);
                assert_eq!(unchanged[0].1.pos, lower[0].1.pos);
            }
        }
        assert!(variants.contains("default") && variants.contains("energy"));
        // Test renderer and damage frames at a right angle to the starting hull.
        // Paired v1 layouts remain deliberately rigid.
        for u in &mut sim.units {
            if u.kind != Tank || u.authored_template().is_none() { continue; }
            let split = usize::from(u.body.turret_y);
            u.update_pose(u.motion.drive.head + fx::angle::QUARTER);
            assert_eq!(u.root_frame(0), u.pose);
            let expected = if split == 0 { u.pose.x } else { u.pose.z };
            let direction = bevy::math::Vec3::new(expected.x.to_f64_lossy() as f32,
                expected.y.to_f64_lossy() as f32, expected.z.to_f64_lossy() as f32);
            let (rot, _) = super::super::moving::weapon_picture(u);
            assert!((rot * bevy::math::Vec3::X).dot(direction) > 0.999);
            assert_eq!(u.root_frame(split), u.muzzle_frame(&u.pose,u.turret_delta,u.turret_pitch));
        }
    }
}

#[cfg(test)]
#[path = "studio_traverse_tests.rs"]
mod traverse_tests;
