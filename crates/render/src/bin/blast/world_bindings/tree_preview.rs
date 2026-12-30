//! Immutable, explicit Studio preview. The map manifest still owns the blocks.
//! Only slots that the built-in tree modules already own can be overridden.
use super::{BindingSource, BlastRange, CONIFERS, laboratory, matches_map, pack, proving_ground, studio_trees};
use bevy::{mesh::VertexAttributeValues, prelude::Vec3};
use render::world_props::surface::SurfaceKind;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::OnceLock,
};

const MAX_LIBRARY: usize = 8 * 1024 * 1024;
const LARGE: usize = 5_592_404;
const SMALL: usize = 1_398_100;
const NEEDLES: &[u8; LARGE] = include_bytes!("../../../../../../data/asset-studio/world/range-needles.rgba");
const PINES: &[u8; LARGE] = include_bytes!("../../../../../../data/asset-studio/world/range-pines.rgba");
const LEAVES: &[u8; SMALL] = include_bytes!("../../../../../../data/asset-studio/world/range-leaves.rgba");
const STOCK_COVERAGE: [f32; 4] = [0.439, 0.360, 0.235, 0.148];

#[derive(Default)]
pub(crate) struct Request {
    library: Option<PathBuf>,
    needles: Option<PathBuf>,
    pines: Option<PathBuf>,
    leaves: Option<PathBuf>,
}

fn fail(message: impl std::fmt::Display) -> ! {
    eprintln!("--tree-library: {message}");
    std::process::exit(2)
}

impl Request {
    pub(crate) fn parse_arg(&mut self, args: &[String], i: &mut usize) {
        let key = args[*i].as_str();
        let slot = match key {
            "--tree-library" => &mut self.library,
            "--tree-needles" => &mut self.needles,
            "--tree-pines" => &mut self.pines,
            "--tree-leaves" => &mut self.leaves,
            _ => unreachable!(),
        };
        *i += 1;
        let Some(value) = args.get(*i).filter(|s| !s.is_empty() && !s.starts_with("--")) else {
            fail(format!("{key} requires a file"));
        };
        if slot.replace(PathBuf::from(value)).is_some() {
            fail(format!("duplicate {key}"));
        }
    }

    pub(crate) fn install(self, verify_packs: bool) {
        let Some(path) = self.library else {
            if self.needles.is_some() || self.pines.is_some() || self.leaves.is_some() {
                fail("atlas overrides require a WKM3 tree library");
            }
            return;
        };
        if verify_packs {
            fail("--verify-packs does not load a scene");
        }
        let load = || -> Result<Preview, String> {
            let bytes = bounded(&path, MAX_LIBRARY)?;
            let parts = validate(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            let (needles, coverage) = atlas(self.needles.as_deref(), 1024, 2, STOCK_COVERAGE)?;
            let (pines, _) = atlas(self.pines.as_deref(), 1024, 4, [0.; 8])?;
            let (leaves, _) = atlas(self.leaves.as_deref(), 512, 1, [0.; 1])?;
            Ok(Preview { parts, hash: digest(&bytes), needles, coverage, pines, leaves })
        };
        if PREVIEW.set(load().unwrap_or_else(|e| fail(e))).is_err() {
            fail("already installed");
        }
    }
}

struct Preview {
    hash: String,
    parts: pack::Library,
    needles: Option<Box<[u8; LARGE]>>,
    coverage: [f32; 4],
    pines: Option<Box<[u8; LARGE]>>,
    leaves: Option<Box<[u8; SMALL]>>,
}

static PREVIEW: OnceLock<Preview> = OnceLock::new();

pub(super) fn needles() -> &'static [u8; LARGE] {
    PREVIEW.get().and_then(|p| p.needles.as_deref()).unwrap_or(NEEDLES)
}
pub(super) fn needle_coverage() -> [f32; 4] {
    PREVIEW.get().map_or(STOCK_COVERAGE, |p| p.coverage)
}
pub(crate) fn pines() -> &'static [u8; LARGE] {
    PREVIEW.get().and_then(|p| p.pines.as_deref()).unwrap_or(PINES)
}
pub(super) fn leaves() -> &'static [u8; SMALL] {
    PREVIEW.get().and_then(|p| p.leaves.as_deref()).unwrap_or(LEAVES)
}

fn digest(bytes: &[u8]) -> String {
    laboratory::replay_digest::sha256(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn bounded(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let error = |e| format!("{}: {e}", path.display());
    let file = File::open(path).map_err(error)?;
    let meta = file.metadata().map_err(error)?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > limit as u64 {
        return Err(format!("{}: expected a file of 1..={limit} bytes", path.display()));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(error)?;
    if bytes.len() as u64 != meta.len() {
        return Err(format!("{}: size changed during read", path.display()));
    }
    Ok(bytes)
}

// Exact raw RGBA8 chain. A blank far chart would also break root_pivots().
// Measure each needle island once for the shared sky/porosity bake.
fn atlas<const N: usize, const C: usize>(
    path: Option<&Path>, side: usize, columns: usize, stock: [f32; C],
) -> Result<(Option<Box<[u8; N]>>, [f32; C]), String> {
    let Some(path) = path else { return Ok((None, stock)) };
    let bytes: Box<[u8; N]> = bounded(path, N)?.into_boxed_slice().try_into()
        .map_err(|_| format!("{}: expected {N} RGBA mip bytes", path.display()))?;
    let coverage = chart_coverage::<C>(&bytes[..], side, columns)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((Some(bytes), coverage))
}

fn chart_coverage<const C: usize>(
    bytes: &[u8], side: usize, columns: usize,
) -> Result<[f32; C], String> {
    let mut counts = [0usize; C];
    let mut src = bytes;
    let mut width = side;
    while width > 0 {
        let size = width * width * 4;
        let level = src.get(..size).ok_or("incomplete mip chain")?;
        if width == side {
            for (y, row) in level.chunks_exact(side * 4).enumerate() {
                for (x, tile) in row.chunks_exact(side / columns * 4).enumerate() {
                    counts[y / (side / (C / columns)) * columns + x] +=
                        tile.chunks_exact(4).filter(|p| p[3] >= 108).count();
                }
            }
        } else if !level.chunks_exact(4).any(|p| p[3] != 0) {
            return Err(format!("empty mip at {width}"));
        }
        src = &src[size..];
        width /= 2;
    }
    let pixels = side * side / C;
    if !src.is_empty() || counts.iter().any(|&n| n == 0 || n == pixels) {
        return Err("invalid chain or missing cutout chart".into());
    }
    // Match the precision of the baked constants, including byte-identical A/B.
    Ok(counts.map(|n| (1000. * n as f32 / pixels as f32).round() / 1000.))
}

fn validate(bytes: &[u8]) -> Result<pack::Library, String> {
    if !bytes.starts_with(b"WKM3") || bytes.len() > MAX_LIBRARY {
        return Err("expected WKM3 within 8 MiB".into());
    }
    // Always use the complete external decoder, including duplicate names and
    // invalid vertices in non-tree records. Never publish those other records.
    let mut decoded = pack::decode(bytes).ok_or("invalid WKM3 library")?;
    let mut parts = pack::Library::new();
    let mut take = |name: &str, cutout: bool| -> Result<usize, String> {
        let entry = decoded.remove(name).ok_or_else(|| format!("missing {name}"))?;
        let surface = if cutout { SurfaceKind::FoliageCards } else { SurfaceKind::Bark };
        if entry.is_window || !entry.cast_shadow || entry.alpha_mask != cutout
            || entry.surface != surface || !usable(&entry, cutout)
        {
            return Err(format!("invalid tree mesh or material {name}"));
        }
        let n = pack::mesh_triangles(&entry.mesh);
        parts.insert(name.into(), entry);
        Ok(n)
    };
    for tree in &CONIFERS[..studio_trees::FIELD] {
        let [near, mid, far] = tree.crown;
        let counts = [take(near, true)?, take(mid, true)?, take(far, true)?];
        if counts[0] <= counts[1] || counts[1] <= counts[2] {
            return Err(format!("{near}: expected decreasing LOD triangles {counts:?}"));
        }
        take(tree.limbs, false)?;
    }
    for name in ["range_ash", "range_birch"] {
        take(name, true)?;
        take(&format!("{name}_bark"), false)?;
    }
    Ok(parts)
}

fn usable(entry: &pack::MeshEntry, cutout: bool) -> bool {
    use bevy::prelude::Mesh;
    let Some(VertexAttributeValues::Float32x3(pos)) = entry.mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else { return false };
    let Some(VertexAttributeValues::Float32x2(uv)) = entry.mesh.attribute(Mesh::ATTRIBUTE_UV_0)
        else { return false };
    if cutout && (pos.len() > u16::MAX as usize || uv.iter().flatten().any(|v| !(0.0..=1.0).contains(v))) {
        return false;
    }
    // Tiny offcuts are legal. Require at least one real surface, with a
    // noncollapsed atlas footprint on alpha-tested parts.
    pos.chunks_exact(3).zip(uv.chunks_exact(3)).any(|(p, t)| {
        let [a, b, c] = [0, 1, 2].map(|i| Vec3::from_array(p[i]));
        let area = (b - a).cross(c - a).length_squared();
        let duv = (t[1][0] - t[0][0]) * (t[2][1] - t[0][1])
            - (t[1][1] - t[0][1]) * (t[2][0] - t[0][0]);
        area > 0. && (!cutout || duv.abs() > 0.)
    })
}

pub(super) fn reject_invalid_kit() {
    if PREVIEW.get().is_some() {
        fail("the requested world-kit failed validation");
    }
}

// Recipes are assembled before app.run(). A valid WKM3 on an incompatible
// scene must not produce a success receipt for a silent stock fallback.
pub(super) fn confirm(maps: &[pack::Kit], shapes: &[u8], sim: &BlastRange) {
    let Some(p) = PREVIEW.get() else { return };
    let Some(map) = sim.layout.as_ref() else { fail("requires a scene with bound trees") };
    let Some(kit) = maps.iter().find(|k| matches_map(k, map)) else {
        fail("no matching world-kit owners for this scene")
    };
    let target = if proving_ground(map) {
        "range"
    } else {
        let profiles = studio_trees::scan(
            BindingSource::Layout(map, Some(kit)), studio_trees::stock_core(shapes),
        );
        if profiles.is_empty() {
            fail("no compatible Studio trees in this scene");
        }
        "studio"
    };
    println!(
        "TREE_LIBRARY loaded sha256={} needles_sha256={} pines_sha256={} leaves_sha256={} target={target}",
        p.hash, digest(needles()), digest(pines()), digest(leaves()),
    );
}

// Overlay the same slots as the trusted built-in library, before materials,
// pricing and needle lighting. The private field aliases stay private.
fn overlay(lib: &mut pack::Library, parts: &pack::Library, range: bool, field: bool) -> usize {
    let mut count = 0;
    let mut replace = |from: &str, to: &str| {
        let src = &parts[from];
        let dst = lib.get_mut(to).expect("built-in tree slot");
        dst.mesh.clone_from(&src.mesh);
        dst.material.clone_from(&src.material);
        dst.surface = src.surface;
        dst.cast_shadow = src.cast_shadow;
        dst.is_window = src.is_window;
        dst.alpha_mask = src.alpha_mask;
        count += 1;
    };
    if range {
        for name in parts.keys() {
            replace(name, name);
        }
    } else {
        for tree in CONIFERS.iter().filter(|t| studio_trees::fixed(t.crown[0]).is_some()) {
            let private = tree.crown == CONIFERS[studio_trees::FIELD].crown;
            if private && !field { continue; }
            let from = if private { &CONIFERS[0] } else { tree };
            for (name, alias) in from.crown.into_iter().chain([from.limbs])
                .zip(tree.crown.into_iter().chain([tree.limbs]))
            {
                replace(name, alias);
            }
        }
    }
    count
}

pub(super) fn apply(lib: &mut pack::Library, range: bool, studio: bool, field: bool) {
    let Some(p) = PREVIEW.get() else { return };
    if !range && !studio { return; }
    let count = overlay(lib, &p.parts, range, field);
    let target = if range { "range" } else { "studio" };
    println!("TREE_LIBRARY bound target={target} parts={count}");
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODULES: &[u8] = include_bytes!("../../../../../../data/asset-studio/world/range-industrial.bin");

    #[test]
    fn tree_preview_validates_all_wkm3_records_and_lods() {
        assert!(validate(b"WKM2").is_err());
        assert!(validate(&MODULES[..MODULES.len() - 1]).is_err());
        let edit = |key: &[u8], offset: usize, value: u8| {
            let mut bytes = MODULES.to_vec();
            let start = bytes.windows(key.len()).position(|s| s == key).unwrap();
            bytes[start + offset] = value;
            bytes
        };
        // A renamed crown is still well-formed WKM3.
        let missing = edit(b"range_veteran_edge_far", 0, b'x');
        assert!(validate(&missing).err().unwrap().contains("missing range_veteran_edge_far"));
        let name = b"range_fir_edge_mid";
        let no_shadows = edit(name, name.len() + 9, pack::MAT_FLAG_ALPHA_MASK | pack::MAT_FLAG_NO_CAST_SHADOW);
        assert!(validate(&no_shadows).err().unwrap().contains("range_fir_edge_mid"));
        let corrupt_factory = edit(b"range_cabin", b"range_cabin".len() + 9, 255);
        assert!(validate(&corrupt_factory).is_err());
        let mut duplicate = MODULES.to_vec();
        duplicate.extend_from_slice(&MODULES[4..]);
        assert!(validate(&duplicate).is_err());
    }

    #[test]
    fn tree_preview_keeps_industry_and_private_field_slots_separate() {
        let mut preview = validate(MODULES).unwrap();
        assert_eq!(preview.len(), 28);
        assert!(!preview.contains_key("range_cabin"));
        preview.get_mut("pine").unwrap().material.metallic = 0.123;
        preview.get_mut("range_fir_mid").unwrap().material.metallic = 0.321;
        let mut range = pack::decode(MODULES).unwrap();
        range.get_mut("range_cabin").unwrap().material.metallic = 0.456;
        assert_eq!(overlay(&mut range, &preview, true, false), 28);
        assert_eq!(range["range_cabin"].material.metallic, 0.456);
        assert_eq!(range["pine"].material.metallic, 0.123);
        for field in [false, true] {
            let mut studio = studio_trees::modules(MODULES, field);
            assert_eq!(overlay(&mut studio, &preview, false, field), if field { 16 } else { 12 });
            assert_eq!(studio["range_fir_mid"].material.metallic, 0.321);
            assert!(!studio.contains_key("pine") && !studio.contains_key("range_cabin"));
            if field {
                assert_eq!(studio[CONIFERS[studio_trees::FIELD].crown[0]].material.metallic, 0.123);
            }
        }
    }

    #[test]
    fn tree_preview_checks_every_chart_and_mip_and_matches_stock_coverage() {
        assert_eq!(chart_coverage::<4>(NEEDLES, 1024, 2).unwrap(), STOCK_COVERAGE);
        assert!(chart_coverage::<8>(PINES, 1024, 4).is_ok());
        assert!(chart_coverage::<1>(LEAVES, 512, 1).is_ok());
        let mut chain = vec![0u8; (4 * 4 + 2 * 2 + 1) * 4];
        for pixel in [0, 2, 8, 10, 16, 20] {
            chain[pixel * 4 + 3] = 255;
        }
        assert_eq!(chart_coverage::<4>(&chain, 4, 2).unwrap(), [0.25; 4]);
        assert!(chart_coverage::<4>(&chain[..chain.len()-1], 4, 2).is_err());
        chain[10 * 4 + 3] = 0;
        assert!(chart_coverage::<4>(&chain, 4, 2).is_err());
    }
}
