//! Complete per-unit VXM1 and VXM2 meshes bound to Foundry templates.
//!
//! Each registered kind loads its immutable VXM byte stream lazily once on first
//! bind from external `assets/packs/fleet.vpak` (`FLPK v1`) or the fallback
//! `data/asset-studio/foundry/<Unit>/model.vxm` path on disk (zero embedded
//! `.vxm` blobs in the binary). No legacy VXP gallery or VXF overlay data is
//! consulted or mixed for Foundry templates.
use super::pbr_mesh::{EvictedPbrKtx2, PbrTextures};
use super::{Cell, Pack, Portion, Reader, Rigid, UnitBody, MAX_BYTES, OUTSIDE};
use crate::{look, model::vpak};
use modding::range::RangeUnitKind;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};

/// Reserved catalog index range (`160..224`) disjoint from legacy VXP packs.
pub const INDEX_BASE: u8 = 160;
/// Reserved catalog index base (`224..`) for Foundry variant packs, disjoint from `160..224`.
pub const VARIANT_INDEX_BASE: u8 = 224;
const _: () = assert!(RangeUnitKind::COUNT <= (VARIANT_INDEX_BASE - INDEX_BASE) as usize);
const Q: u16 = 64;

static PACKS: [OnceLock<Option<Pack>>; RangeUnitKind::COUNT] =
    [const { OnceLock::new() }; RangeUnitKind::COUNT];
static SKOBA_PACKS: [OnceLock<Option<Pack>>; 2] = [const { OnceLock::new() }; 2];
/// Transient staging buffer for validated VXM2 v2/v3 KTX2 blobs between initial
/// `bound_variant` parse and `StudioMaps` / `PbrMaterialBank` GPU `Assets<Image>` upload,
/// keeping `0` bytes of raw KTX2 data permanently locked inside `OnceLock<Option<Pack>>`.
static STAGED_KTX2: Mutex<BTreeMap<u8, EvictedPbrKtx2>> = Mutex::new(BTreeMap::new());
/// Set once startup preloading finishes (`release_staged_pbr_ktx2`) so post-startup
/// geometry-only binds (e.g. `ghost::setup` or `F3`) drop evicted KTX2 blobs immediately
/// instead of re-populating `STAGED_KTX2`; `PreparedMaps::decode` stream-reloads on demand.
static KTX2_STAGING_CLOSED: AtomicBool = AtomicBool::new(false);
/// Source paths for `--studio` preloaded VXM2 v2/v3 packs so evicted KTX2 blobs can
/// still reload on demand after `release_staged_pbr_ktx2`.
static PRELOADED_PATHS: Mutex<BTreeMap<u8, PathBuf>> = Mutex::new(BTreeMap::new());

fn vxm_key(kind: RangeUnitKind) -> Option<&'static str> {
    macro_rules! foundry_models {
        ($($unit:ident),* $(,)?) => {
            #[allow(unreachable_patterns)]
            match kind {
                $(RangeUnitKind::$unit => Some(stringify!($unit)),)*
                _ => None,
            }
        };
    }
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../data/asset-studio/foundry/catalog.in"
    ))
}

/// Returns `true` if `kind` is listed in the Foundry catalog (`catalog.in`).
pub fn registered(kind: RangeUnitKind) -> bool {
    vxm_key(kind).is_some()
}

fn skoba_variant_keys(form: u8) -> Option<[&'static str; 2]> {
    if !registered(RangeUnitKind::SkobaDrone) {
        return None;
    }
    match form {
        1 => Some(["SkobaDrone/compact", "SkobaDrone_compact"]),
        2 => Some(["SkobaDrone/cargo", "SkobaDrone_cargo"]),
        _ => None,
    }
}

fn load_bytes(kind: RangeUnitKind, variant: u8) -> Option<Box<[u8]>> {
    match (kind, variant) {
        (_, 0) => vpak::load_fleet_vxm(vxm_key(kind)?),
        (RangeUnitKind::SkobaDrone, 1 | 2) => {
            let [primary, alt] = skoba_variant_keys(variant)?;
            vpak::load_fleet_vxm(primary).or_else(|| vpak::load_fleet_vxm(alt))
        }
        _ => None,
    }
}

pub fn available(kind: RangeUnitKind) -> bool {
    vxm_key(kind).is_some_and(vpak::has_fleet_vxm)
}

pub fn available_variant(kind: RangeUnitKind, variant: u8) -> bool {
    match (kind, variant) {
        (_, 0) => available(kind),
        (RangeUnitKind::SkobaDrone, 1 | 2) => {
            skoba_variant_keys(variant).is_some_and(|keys| keys.into_iter().any(vpak::has_fleet_vxm))
        }
        _ => false,
    }
}

pub fn variant_index(kind: RangeUnitKind, variant: u8) -> Option<u8> {
    match (kind, variant) {
        (_, 0) => INDEX_BASE.checked_add(u8::try_from(kind.index()).ok()?),
        (RangeUnitKind::SkobaDrone, 1) => Some(VARIANT_INDEX_BASE),
        (RangeUnitKind::SkobaDrone, 2) => VARIANT_INDEX_BASE.checked_add(1),
        _ => None,
    }
}

pub(super) fn is_foundry(pack: &Pack) -> bool {
    matches!(pack.data.get(..4), Some(b"VXM1" | b"VXM2"))
}

fn labels(kind: RangeUnitKind) -> (&'static str, &'static str) {
    match kind {
        RangeUnitKind::EclipseT1 => ("Eclipse T1", "ECL-01"),
        RangeUnitKind::AegisVortexT1 => ("Aegis Vortex T1", "AEG-T1"),
        RangeUnitKind::BehemothT3 => ("Behemoth T3", "BHM-3K"),
        RangeUnitKind::NimbusT4 => ("Nimbus T4", "NMB-3K"),
        RangeUnitKind::Tank => ("Tank", "TNK-1"),
        RangeUnitKind::Strider => ("Strider", "STR-1"),
        RangeUnitKind::Spider => ("Spider", "SPD-1"),
        RangeUnitKind::Artillery => ("Artillery", "ART-1"),
        RangeUnitKind::TurretT1 => ("Turret T1", "TUR-1"),
        RangeUnitKind::TurretT2 => ("Turret T2", "TUR-2"),
        RangeUnitKind::Base => ("Base", "BASE"),
        RangeUnitKind::ArtilleryT2 => ("Artillery T2", "ART-2"),
        RangeUnitKind::ArtilleryTurretT2 => ("Artillery Turret T2", "ATUR-2"),
        RangeUnitKind::ArtilleryTurretT3 => ("Artillery Turret T3", "ATUR-3"),
        RangeUnitKind::NuclearSilo => ("Nuclear Silo", "SILO"),
        RangeUnitKind::Crawler => ("Crawler", "CRW-1"),
        RangeUnitKind::LightningTank => ("Lightning Tank", "LTNK"),
        RangeUnitKind::EidolonTank => ("Eidolon Tank", "EID-1"),
        RangeUnitKind::Walker04 => ("Walker 04", "WLK-4"),
        RangeUnitKind::RazlomT3 => ("Razlom T3", "RZL-3"),
        RangeUnitKind::GrebenStorage => ("Greben Storage", "GRB-S"),
        RangeUnitKind::KilFactoryT1 => ("Kil Factory T1", "KIL-1"),
        RangeUnitKind::KilFactoryT2 => ("Kil Factory T2", "KIL-2"),
        RangeUnitKind::KilFactoryT3 => ("Kil Factory T3", "KIL-3"),
        RangeUnitKind::KilFactoryT4 => ("Kil Factory T4", "KIL-4"),
        RangeUnitKind::SkobaDrone => ("Skoba Drone", "SKB-D"),
        RangeUnitKind::Commander => ("Commander", "CMD-1"),
        RangeUnitKind::PowerPlantT1 => ("Power Plant T1", "PWR-1"),
        RangeUnitKind::PowerPlantT2 => ("Power Plant T2", "PWR-2"),
        RangeUnitKind::PowerPlantT3 => ("Power Plant T3", "PWR-3"),
        RangeUnitKind::PryahaT4 => ("Pryaha T4", "PRY-4"),
        RangeUnitKind::KupelT4 => ("Kupel T4", "KPL-4"),
        RangeUnitKind::Meridian => ("Meridian", "MRD-1"),
        RangeUnitKind::Iris => ("Iris", "IRS-1"),
        RangeUnitKind::Fumarole => ("Fumarole", "FMR-1"),
        RangeUnitKind::RailLoco => ("Rail Locomotive", "RLC-1"),
        RangeUnitKind::RailWagon => ("Rail Ore Wagon", "RWG-1"),
        RangeUnitKind::RailDeck => ("Rail Flat Deck", "RDK-1"),
        RangeUnitKind::RailBorer => ("Rail Tunnel Borer", "RBR-1"),
        RangeUnitKind::RailLoader => ("Rail Loader", "RLD-1"),
        RangeUnitKind::RailDepot => ("Rail Depot", "RDP-1"),
        RangeUnitKind::RailFieldFactory => ("Rail Field Factory", "RFF-1"),
    }
}

fn parse_group(r: &mut Reader<'_>, size: Cell, split: u8) -> Option<Rigid> {
    let [nx, ny, nz] = size.map(usize::from);
    let volume = nx.checked_mul(ny)?.checked_mul(nz)?;
    let count = r.short()?;
    if count == 0 || count == OUTSIDE || usize::from(count) > volume {
        return None;
    }
    let mut cells = Vec::with_capacity(usize::from(count));
    let mut lookup = Vec::with_capacity(usize::from(count));
    let mut frame_cells = [0usize; 2];
    for id in 0..count {
        let i = r.number()?;
        let code = r.byte()?;
        let finish = code >> 4;
        let role = code & 15;
        if i >= volume
            || finish == 0
            || usize::from(finish) > look::FINISHES
            || !matches!(role, 1..=5)
        {
            return None;
        }
        let p = [
            (i % nx) as u8,
            (i / nx % ny) as u8,
            (i / (nx * ny)) as u8,
        ];
        frame_cells[usize::from(p[1] < split)] += 1;
        cells.push((p, code));
        lookup.push((p, id));
    }
    lookup.sort_unstable();
    if lookup.windows(2).any(|w| w[0].0 == w[1].0) {
        return None;
    }
    let total = r.number()?;
    if total == 0 || total > usize::from(u16::MAX) {
        return None;
    }
    let mut solids = Vec::with_capacity(total);
    let mut incident = Vec::new();
    for index in 0..total {
        let solid = r.solid(size, [0; 3], Q, count, false)?;
        if split != 0 {
            let below = |p: &Portion| cells[usize::from(p.owner)].0[1] < split;
            let fixed = below(&solid.portions[0]);
            if solid.portions.iter().any(|p| below(p) != fixed)
                || solid.vertices.iter().any(|v| {
                    let dy = v.y - f32::from(split);
                    (fixed && dy > 0.) || (!fixed && dy < 0.)
                })
            {
                return None;
            }
        }
        incident.extend(solid.portions.iter().map(|p| (p.owner, index as u16)));
        solids.push(solid);
    }
    incident.sort_unstable();
    let neighbours = cells
        .iter()
        .map(|&(p, _)| {
            super::super::SIDES.map(|(_, axis, positive)| {
                let mut q = p;
                q[axis] = if positive {
                    match q[axis].checked_add(1) {
                        Some(v) if v < size[axis] => v,
                        _ => return OUTSIDE,
                    }
                } else {
                    match q[axis].checked_sub(1) {
                        Some(v) => v,
                        None => return OUTSIDE,
                    }
                };
                lookup
                    .binary_search_by_key(&q, |v| v.0)
                    .map_or(OUTSIDE, |k| lookup[k].1)
            })
        })
        .collect();
    // VXM1 has no rest-pose origins; store the frame's local dims in `origin`
    // so `matches` validates every segment without changing `Rigid`'s layout.
    Some(Rigid {
        origin: size,
        frame_cells,
        neighbours,
        lookup,
        incident,
        cells,
        solids,
    })
}

#[allow(dead_code)]
pub(super) fn parse(bytes: &[u8], kind: RangeUnitKind) -> Option<Pack> {
    parse_variant(bytes, kind, 0)
}

pub(super) fn parse_variant(bytes: &[u8], kind: RangeUnitKind, variant: u8) -> Option<Pack> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return None;
    }
    let index = variant_index(kind, variant)?;
    if bytes.get(..4) == Some(super::pbr_mesh::MAGIC.as_slice()) {
        return super::pbr_mesh::parse(bytes, index);
    }
    let mut r = Reader { data: bytes, at: 0 };
    if r.take(4)? != b"VXM1" {
        return None;
    }
    let mm = r.short()?;
    let turret_y = r.byte()?;
    let frame_count = r.byte()?;
    if mm == 0 || frame_count == 0 {
        return None;
    }
    let mut size = [0; 3];
    let mut groups = Vec::with_capacity(usize::from(frame_count));
    for frame in 0..usize::from(frame_count) {
        let dims: Cell = r.take(3)?.try_into().ok()?;
        if dims.contains(&0) {
            return None;
        }
        if frame == 0 {
            size = dims;
            if turret_y != 0 && turret_y >= dims[1] {
                return None;
            }
        }
        let split = if frame == 0 { turret_y } else { 0 };
        groups.push(parse_group(&mut r, dims, split)?);
    }
    if r.at != bytes.len() {
        return None;
    }
    let (title, callsign) = labels(kind);
    Some(Pack {
        index,
        turret_y,
        paint: None,
        team_paint: [0; look::FINISHES],
        size,
        mm,
        title: title.into(),
        callsign: callsign.into(),
        groups,
        data: bytes.into(),
        pbr: None,
    })
}

pub(super) fn matches(pack: &Pack, body: &UnitBody) -> bool {
    if !is_foundry(pack)
        || body.mm != pack.mm
        || body.turret_y != pack.turret_y
        || pack.size != [body.vol.nx, body.vol.ny, body.vol.nz]
        || body.segments.len() + 1 != pack.groups.len()
    {
        return false;
    }
    for (i, rigid) in pack.groups.iter().enumerate() {
        let part = if i == 0 {
            body
        } else {
            let seg = &body.segments[i - 1].body;
            if seg.turret_y != 0 {
                return false;
            }
            seg
        };
        let v = &part.vol;
        if part.mm != pack.mm
            || rigid.origin != [v.nx, v.ny, v.nz]
            || part.solid_count() as usize != rigid.cells.len()
        {
            return false;
        }
        for &(p, code) in &rigid.cells {
            if p[0] >= v.nx || p[1] >= v.ny || p[2] >= v.nz {
                return false;
            }
            let [x, y, z] = p.map(usize::from);
            if !v.get(x, y, z)
                || part.finish_at(x, y, z) != code >> 4
                || part.part_at(x, y, z) as u8 + 1 != code & 15
                || part.cut_at(x, y, z) != 0
            {
                return false;
            }
        }
    }
    true
}

fn kind_and_variant_of_index(index: u8) -> Option<(RangeUnitKind, u8)> {
    if let Some(rel) = index.checked_sub(INDEX_BASE) {
        if let Some(&kind) = RangeUnitKind::ALL.get(usize::from(rel)) {
            return Some((kind, 0));
        }
    }
    match index.checked_sub(VARIANT_INDEX_BASE) {
        Some(0) => Some((RangeUnitKind::SkobaDrone, 1)),
        Some(1) => Some((RangeUnitKind::SkobaDrone, 2)),
        _ => None,
    }
}

fn stage_pbr_ktx2_if_open(index: u8, blobs: EvictedPbrKtx2) {
    if !KTX2_STAGING_CLOSED.load(Ordering::Acquire) {
        if let Ok(mut staged) = STAGED_KTX2.lock() {
            if !KTX2_STAGING_CLOSED.load(Ordering::Relaxed) {
                staged.insert(index, blobs);
            }
        }
    }
}

pub(super) fn register_preloaded_pbr_pack(
    index: u8,
    path: &Path,
    blobs: Option<EvictedPbrKtx2>,
) {
    if let Some(blobs) = blobs {
        if let Ok(mut paths) = PRELOADED_PATHS.lock() {
            paths.insert(index, path.to_path_buf());
        }
        stage_pbr_ktx2_if_open(index, blobs);
    }
}

fn load_variant(kind: RangeUnitKind, variant: u8, template: &UnitBody) -> Option<Pack> {
    let bytes = load_bytes(kind, variant)?;
    let mut pack = parse_variant(&bytes, kind, variant)?;
    if !matches(&pack, template) {
        return None;
    }
    if let Some(pbr) = pack.pbr.as_mut() {
        if let Some(blobs) = pbr.textures.take_ktx2_blobs() {
            stage_pbr_ktx2_if_open(pack.index, blobs);
        }
    }
    Some(pack)
}

/// Take staged KTX2 blobs for `index` (zero second disk read on initial warmup),
/// or transparently stream-parse only the KTX2 header prefix from `fleet.vpak` / disk
/// if already evicted.
pub fn take_or_reload_pbr_ktx2_by_index(index: u8) -> Option<EvictedPbrKtx2> {
    if let Ok(mut staged) = STAGED_KTX2.lock() {
        if let Some(blobs) = staged.remove(&index) {
            return Some(blobs);
        }
    }
    if let Some((kind, variant)) = kind_and_variant_of_index(index) {
        let bytes = load_bytes(kind, variant)?;
        return super::pbr_mesh::parse_vxm2_ktx2_blobs(&bytes);
    }
    let path = PRELOADED_PATHS
        .lock()
        .ok()
        .and_then(|paths| paths.get(&index).cloned())?;
    let bytes = std::fs::read(path).ok()?;
    super::pbr_mesh::parse_vxm2_ktx2_blobs(&bytes)
}

/// Resolve evicted KTX2 blobs for a static Foundry or `--studio` preloaded `PbrTextures`
/// reference by matching its slot in `PACKS` / `SKOBA_PACKS` / `MODELS`.
pub fn take_or_reload_pbr_ktx2(tex: &PbrTextures) -> Option<EvictedPbrKtx2> {
    for slot in PACKS.iter().chain(SKOBA_PACKS.iter()) {
        if let Some(Some(pack)) = slot.get() {
            if pack
                .pbr_textures()
                .is_some_and(|candidate| std::ptr::eq(candidate, tex))
            {
                return take_or_reload_pbr_ktx2_by_index(pack.index);
            }
        }
    }
    if let Some(models) = super::MODELS.get() {
        for pack in models {
            if pack
                .pbr_textures()
                .is_some_and(|candidate| std::ptr::eq(candidate, tex))
            {
                return take_or_reload_pbr_ktx2_by_index(pack.index);
            }
        }
    }
    None
}

/// Drop all remaining staged KTX2 blobs from CPU heap once GPU `Assets<Image>`
/// upload completes and close startup staging so post-startup geometry-only binds
/// never re-populate `STAGED_KTX2`, returning the raw KTX2 bytes released in this call.
pub fn release_staged_pbr_ktx2() -> usize {
    let Ok(mut staged) = STAGED_KTX2.lock() else {
        KTX2_STAGING_CLOSED.store(true, Ordering::Release);
        return 0;
    };
    KTX2_STAGING_CLOSED.store(true, Ordering::Release);
    let freed: usize = staged.values().map(EvictedPbrKtx2::byte_len).sum();
    *staged = BTreeMap::new();
    freed
}

/// Total raw KTX2 bytes permanently retained inside `static PACKS` + `SKOBA_PACKS` + `MODELS`
/// (`0` bytes after eviction).
pub fn permanent_pack_ktx2_bytes() -> usize {
    let foundry_bytes: usize = PACKS
        .iter()
        .chain(SKOBA_PACKS.iter())
        .filter_map(|slot| slot.get().and_then(Option::as_ref))
        .filter_map(Pack::pbr_textures)
        .map(PbrTextures::resident_ktx2_bytes)
        .sum();
    let studio_bytes: usize = super::MODELS
        .get()
        .map_or(0, |models| {
            models
                .iter()
                .filter_map(Pack::pbr_textures)
                .map(PbrTextures::resident_ktx2_bytes)
                .sum()
        });
    foundry_bytes + studio_bytes
}

/// Total raw KTX2 bytes currently waiting in transient `STAGED_KTX2`.
pub fn staged_pbr_ktx2_bytes() -> usize {
    STAGED_KTX2
        .lock()
        .map(|s| s.values().map(EvictedPbrKtx2::byte_len).sum())
        .unwrap_or(0)
}

#[allow(dead_code)]
pub(super) fn bound(kind: RangeUnitKind, template: &UnitBody) -> Option<&'static Pack> {
    bound_variant(kind, 0, template)
}

pub(super) fn bound_variant(
    kind: RangeUnitKind,
    variant: u8,
    template: &UnitBody,
) -> Option<&'static Pack> {
    let slot = match (kind, variant) {
        (_, 0) => &PACKS[kind.index()],
        (RangeUnitKind::SkobaDrone, 1) => &SKOBA_PACKS[0],
        (RangeUnitKind::SkobaDrone, 2) => &SKOBA_PACKS[1],
        _ => return None,
    };
    slot.get_or_init(|| load_variant(kind, variant, template))
        .as_ref()
}

pub(super) fn pack_by_index(index: u8) -> Option<&'static Pack> {
    if let Some(rel) = index.checked_sub(INDEX_BASE) {
        if let Some(slot) = PACKS.get(usize::from(rel)) {
            return slot.get().and_then(Option::as_ref);
        }
    }
    if let Some(rel) = index.checked_sub(VARIANT_INDEX_BASE) {
        if let Some(slot) = SKOBA_PACKS.get(usize::from(rel)) {
            return slot.get().and_then(Option::as_ref);
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VxmReport {
    pub frames: usize,
    pub cells: usize,
    pub solids: usize,
    pub portions: usize,
}

/// Validate an arbitrary VXM1 stream against a preflighted `UnitBody` without touching caches.
pub fn verify(kind: RangeUnitKind, template: &UnitBody, bytes: &[u8]) -> Result<VxmReport, String> {
    verify_variant(kind, 0, template, bytes)
}

/// Validate an arbitrary VXM1 stream for a specific Foundry variant (`0` = base, `1` = compact, `2` = cargo).
pub fn verify_variant(
    kind: RangeUnitKind,
    variant: u8,
    template: &UnitBody,
    bytes: &[u8],
) -> Result<VxmReport, String> {
    if variant_index(kind, variant).is_none() {
        return Err(format!("{kind:?}: unsupported foundry variant {variant}"));
    }
    let pack = parse_variant(bytes, kind, variant).ok_or_else(|| diagnose_parse(kind, bytes))?;
    if !matches(&pack, template) {
        return Err(diagnose_match(kind, &pack, template));
    }
    let (cells, solids, portions) = pack.groups.iter().fold((0, 0, 0), |(c, s, p), g| {
        (c + g.cells.len(), s + g.solids.len(), p + g.solids.iter().map(|x| x.portions.len()).sum::<usize>())
    });
    Ok(VxmReport { frames: pack.groups.len(), cells, solids, portions })
}

#[cfg(test)]
mod skoba_variant_tests {
    use super::*;

    #[test]
    fn variant_indices_stay_in_reserved_slots_without_colliding_with_base_range() {
        assert!(
            usize::from(INDEX_BASE) + RangeUnitKind::COUNT <= usize::from(VARIANT_INDEX_BASE)
        );
        let mut base_indices = Vec::with_capacity(RangeUnitKind::COUNT);
        for kind in RangeUnitKind::ALL {
            let idx = variant_index(kind, 0).expect("base foundry index");
            assert!(idx >= INDEX_BASE && idx < VARIANT_INDEX_BASE);
            assert!(!base_indices.contains(&idx));
            base_indices.push(idx);
            if kind != RangeUnitKind::SkobaDrone {
                assert_eq!(variant_index(kind, 1), None);
                assert_eq!(variant_index(kind, 2), None);
            }
        }
        let compact = variant_index(RangeUnitKind::SkobaDrone, 1).expect("compact index");
        let cargo = variant_index(RangeUnitKind::SkobaDrone, 2).expect("cargo index");
        assert_eq!(compact, VARIANT_INDEX_BASE);
        assert_eq!(cargo, VARIANT_INDEX_BASE + 1);
        assert_eq!(variant_index(RangeUnitKind::SkobaDrone, 3), None);
        assert!(!base_indices.contains(&compact));
        assert!(!base_indices.contains(&cargo));
    }

    #[test]
    fn skoba_variant_packs_follow_catalog_availability_and_indices() {
        for kind in RangeUnitKind::ALL {
            assert_eq!(available_variant(kind, 0), available(kind));
            if kind != RangeUnitKind::SkobaDrone {
                assert!(!available_variant(kind, 1));
                assert!(!available_variant(kind, 2));
            }
        }
        assert!(verify_variant(RangeUnitKind::Tank, 1, &UnitBody::new(4, 4, 4, 1), b"VXM1").is_err());

        if available(RangeUnitKind::SkobaDrone) {
            assert!(available_variant(RangeUnitKind::SkobaDrone, 1));
            assert!(available_variant(RangeUnitKind::SkobaDrone, 2));
            let p0 = parse_variant(
                &load_bytes(RangeUnitKind::SkobaDrone, 0).unwrap(),
                RangeUnitKind::SkobaDrone,
                0,
            )
            .expect("SkobaDrone base VXM");
            let p1 = parse_variant(
                &load_bytes(RangeUnitKind::SkobaDrone, 1).unwrap(),
                RangeUnitKind::SkobaDrone,
                1,
            )
            .expect("SkobaDrone compact VXM");
            let p2 = parse_variant(
                &load_bytes(RangeUnitKind::SkobaDrone, 2).unwrap(),
                RangeUnitKind::SkobaDrone,
                2,
            )
            .expect("SkobaDrone cargo VXM");
            assert!(is_foundry(&p0) && is_foundry(&p1) && is_foundry(&p2));
            assert_eq!(
                p0.index,
                variant_index(RangeUnitKind::SkobaDrone, 0).unwrap()
            );
            assert_eq!(p1.index, VARIANT_INDEX_BASE);
            assert_eq!(p2.index, VARIANT_INDEX_BASE + 1);
            assert_ne!(p0.index, p1.index);
            assert_ne!(p0.index, p2.index);
            assert_ne!(p1.index, p2.index);
        } else {
            assert!(!available_variant(RangeUnitKind::SkobaDrone, 1));
            assert!(!available_variant(RangeUnitKind::SkobaDrone, 2));
            if let Some(sample) = RangeUnitKind::ALL
                .into_iter()
                .find_map(|k| load_bytes(k, 0))
            {
                let p1 = parse_variant(&sample, RangeUnitKind::SkobaDrone, 1)
                    .expect("variant 1 parse");
                let p2 = parse_variant(&sample, RangeUnitKind::SkobaDrone, 2)
                    .expect("variant 2 parse");
                assert!(is_foundry(&p1) && is_foundry(&p2));
                assert_eq!(p1.index, VARIANT_INDEX_BASE);
                assert_eq!(p2.index, VARIANT_INDEX_BASE + 1);
            }
        }
    }

    #[test]
    fn skoba_vxm2_variants_parse_with_distinct_indices_and_pbr_textures() {
        use super::super::pbr_mesh::{PbrVertex, MAGIC};
        use super::super::qoi;
        use crate::model::pbr_cut::Surface;

        let make_vxm2 = |albedo_rgb: [u8; 3], emissive_strength: f32| -> Vec<u8> {
            let albedo = qoi::encode_rgba(16, 16, &[albedo_rgb[0], albedo_rgb[1], albedo_rgb[2], 255].repeat(256));
            let normal = qoi::encode_rgba(16, 16, &[128, 128, 255, 255].repeat(256));
            let orm = qoi::encode_rgba(16, 16, &[220, 120, 180, 255].repeat(256));
            let emissive = qoi::encode_rgba(16, 16, &[0, 220, 255, 255].repeat(256));
            let mut out = Vec::new();
            out.extend_from_slice(MAGIC);
            out.push(1); // version 1 (QOI)
            out.push(1); // has_emissive
            out.extend_from_slice(&200u16.to_le_bytes()); // mm
            out.push(0); // turret_y
            out.push(1); // frame_count
            out.extend_from_slice(&emissive_strength.to_le_bytes());
            out.extend_from_slice(&1.0f32.to_le_bytes());
            out.extend_from_slice(&1.0f32.to_le_bytes());
            let title = b"Skoba Drone";
            out.push(title.len() as u8);
            out.extend_from_slice(title);
            let call = b"SKB-D";
            out.push(call.len() as u8);
            out.extend_from_slice(call);
            for blob in [&albedo, &normal, &orm, &emissive] {
                out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
                out.extend_from_slice(blob);
            }
            // Frame 0: 2x1x1 with 2 cells (0,0,0) and (1,0,0)
            out.extend_from_slice(&[2u8, 1, 1]);
            out.extend_from_slice(&2u16.to_le_bytes());
            for idx in 0u32..2 {
                out.extend_from_slice(&idx.to_le_bytes());
                out.push((1u8 << 4) | 1);
            }
            let verts = [
                PbrVertex { pos: [0.0, 0.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [0.0, 0.0], tan: [1.0, 0.0, 0.0, 1.0] },
                PbrVertex { pos: [1.0, 0.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [0.5, 0.0], tan: [1.0, 0.0, 0.0, 1.0] },
                PbrVertex { pos: [0.0, 1.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [0.0, 1.0], tan: [1.0, 0.0, 0.0, 1.0] },
                PbrVertex { pos: [2.0, 0.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [1.0, 0.0], tan: [1.0, 0.0, 0.0, 1.0] },
                PbrVertex { pos: [1.0, 1.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [0.5, 1.0], tan: [1.0, 0.0, 0.0, 1.0] },
            ];
            out.extend_from_slice(&(verts.len() as u32).to_le_bytes());
            for v in verts {
                for f in v.pos { out.extend_from_slice(&f.to_le_bytes()); }
                for f in v.nrm { out.extend_from_slice(&f.to_le_bytes()); }
                for f in v.uv { out.extend_from_slice(&f.to_le_bytes()); }
                for f in v.tan { out.extend_from_slice(&f.to_le_bytes()); }
            }
            // 2 tris: owner 0 and owner 1
            out.extend_from_slice(&2u32.to_le_bytes());
            for ([a, b, c], owner) in [([0u32, 1, 2], 0u16), ([1, 3, 4], 1)] {
                out.extend_from_slice(&a.to_le_bytes());
                out.extend_from_slice(&b.to_le_bytes());
                out.extend_from_slice(&c.to_le_bytes());
                out.extend_from_slice(&owner.to_le_bytes());
                out.push(0); // layer
                out.push(0); // flags
            }
            out
        };

        let raw0 = make_vxm2([120, 140, 160], 3.0);
        let raw1 = make_vxm2([160, 120, 140], 4.0);
        let raw2 = make_vxm2([140, 160, 120], 5.0);
        let p0 = parse_variant(&raw0, RangeUnitKind::SkobaDrone, 0).expect("Skoba form 0 VXM2");
        let p1 = parse_variant(&raw1, RangeUnitKind::SkobaDrone, 1).expect("Skoba compact VXM2");
        let p2 = parse_variant(&raw2, RangeUnitKind::SkobaDrone, 2).expect("Skoba cargo VXM2");

        let expected_ids = [
            variant_index(RangeUnitKind::SkobaDrone, 0).unwrap(),
            VARIANT_INDEX_BASE,
            VARIANT_INDEX_BASE + 1,
        ];
        for ((pack, expected_id), expected_emissive) in
            [(&p0, expected_ids[0]), (&p1, expected_ids[1]), (&p2, expected_ids[2])]
                .into_iter()
                .zip([3.0f32, 4.0, 5.0])
        {
            assert!(is_foundry(pack));
            assert!(pack.is_pbr());
            assert_eq!(pack.catalog_index(), expected_id);
            assert_eq!(pack.pbr_textures().unwrap().emissive_strength, expected_emissive);
            let intact: Vec<_> = pack
                .pbr_surfaces(None, [0.0; 3], [0.2, 0.4, 0.8], |_| true, |_| 0.0, None)
                .map(|(s, _)| s)
                .collect();
            assert_eq!(intact, vec![Surface::Shell(expected_id)]);
            let damaged: Vec<_> = pack
                .pbr_surfaces(None, [0.0; 3], [0.2, 0.4, 0.8], |c| c == [0, 0, 0], |_| 0.0, None)
                .map(|(s, _)| s)
                .collect();
            assert!(damaged.contains(&Surface::Shell(expected_id)));
            assert!(damaged.contains(&Surface::Cut));
        }
        assert_ne!(p0.pbr_textures().unwrap().albedo, p1.pbr_textures().unwrap().albedo);
        assert_ne!(p1.pbr_textures().unwrap().albedo, p2.pbr_textures().unwrap().albedo);

        // Corrupt VXM2 produces a VXM2-specific diagnostic rather than "invalid vxm magic".
        let diag = diagnose_parse(RangeUnitKind::SkobaDrone, &raw0[..12]);
        assert!(diag.contains("vxm2"), "expected VXM2 diagnostic, got: {diag}");
    }
}

fn diagnose_parse(kind: RangeUnitKind, bytes: &[u8]) -> String {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return format!("{kind:?}: vxm size {} out of 1..={MAX_BYTES}", bytes.len());
    }
    if bytes.get(..4) == Some(super::pbr_mesh::MAGIC.as_slice()) {
        if bytes.len() < 10 {
            return format!("{kind:?}: truncated vxm2 header ({} bytes)", bytes.len());
        }
        let version = bytes[4];
        let mm = u16::from_le_bytes([bytes[6], bytes[7]]);
        let ty = bytes[8];
        let frames = bytes[9];
        return format!(
            "{kind:?}: vxm2 v{version} parse failed (mm={mm}, split={ty}, frames={frames}, bytes={})",
            bytes.len()
        );
    }
    let mut r = Reader { data: bytes, at: 0 };
    if r.take(4) != Some(b"VXM1".as_slice()) {
        return format!("{kind:?}: invalid vxm magic");
    }
    let (Some(mm), Some(ty), Some(frames)) = (r.short(), r.byte(), r.byte()) else {
        return format!("{kind:?}: truncated vxm header");
    };
    if mm == 0 || frames == 0 {
        return format!("{kind:?}: invalid vxm header mm={mm} frames={frames}");
    }
    for f in 0..usize::from(frames) {
        let Some(d) = r.take(3) else { return format!("{kind:?}: frame {f}: truncated dims at {}", r.at); };
        let dims: Cell = [d[0], d[1], d[2]];
        if dims.contains(&0) || (f == 0 && ty != 0 && ty >= dims[1]) {
            return format!("{kind:?}: frame {f}: bad dims {dims:?} turret_y={ty}");
        }
        let start = r.at;
        if parse_group(&mut r, dims, if f == 0 { ty } else { 0 }).is_none() {
            return format!("{kind:?}: frame {f}: bad group dims={dims:?} bytes={start}..{}", r.at);
        }
    }
    format!("{kind:?}: vxm parse failed (parsed {}/{})", r.at, bytes.len())
}

fn diagnose_match(kind: RangeUnitKind, pack: &Pack, body: &UnitBody) -> String {
    let root = [body.vol.nx, body.vol.ny, body.vol.nz];
    if body.mm != pack.mm || body.turret_y != pack.turret_y || pack.size != root || body.segments.len() + 1 != pack.groups.len() {
        return format!("{kind:?}: header body=(mm={},split={},size={root:?},frames={}) vxm=(mm={},split={},size={:?},frames={})", body.mm, body.turret_y, body.segments.len() + 1, pack.mm, pack.turret_y, pack.size, pack.groups.len());
    }
    for (i, rigid) in pack.groups.iter().enumerate() {
        let part = if i == 0 { body } else { &body.segments[i - 1].body };
        let (v, dims) = (&part.vol, [part.vol.nx, part.vol.ny, part.vol.nz]);
        if (i > 0 && part.turret_y != 0) || part.mm != pack.mm || rigid.origin != dims || part.solid_count() as usize != rigid.cells.len() {
            return format!("{kind:?}: frame {i}: body=(mm={},split={},dims={dims:?},cells={}) vxm=(mm={},dims={:?},cells={})", part.mm, part.turret_y, part.solid_count(), pack.mm, rigid.origin, rigid.cells.len());
        }
        for &(p, code) in &rigid.cells {
            let [x, y, z] = p.map(usize::from);
            if p[0] >= v.nx || p[1] >= v.ny || p[2] >= v.nz || !v.get(x, y, z) {
                return format!("{kind:?}: frame {i}: cell {p:?} empty in body");
            }
            if part.finish_at(x, y, z) != code >> 4 || part.part_at(x, y, z) as u8 + 1 != code & 15 || part.cut_at(x, y, z) != 0 {
                return format!("{kind:?}: frame {i}: cell {p:?} body=(f={},r={},cut={}) vxm=(f={},r={})", part.finish_at(x, y, z), part.part_at(x, y, z) as u8 + 1, part.cut_at(x, y, z), code >> 4, code & 15);
            }
        }
    }
    format!("{kind:?}: vxm mismatch")
}

#[cfg(test)]
mod tests {
    use super::super::View;
    use super::*;
    use crate::geom::MeshBuf;
    use bevy::math::Vec3;
    use sim_core::blast::RangeUnit;

    fn push_bar(out: &mut Vec<u8>, y0: u16, y1: u16, mat: u8, owners: [u16; 2]) {
        out.push(mat);
        let step = 4 * Q;
        out.extend_from_slice(&12u16.to_le_bytes());
        let verts = [
            [0, y0, 0],
            [1, y0, 0],
            [2, y0, 0],
            [0, y1, 0],
            [1, y1, 0],
            [2, y1, 0],
            [0, y0, 1],
            [1, y0, 1],
            [2, y0, 1],
            [0, y1, 1],
            [1, y1, 1],
            [2, y1, 1],
        ];
        for v in verts {
            for c in v {
                out.extend_from_slice(&(c * step).to_le_bytes());
            }
        }
        let orig: [[u16; 4]; 6] = [
            [0, 3, 5, 2],
            [6, 8, 11, 9],
            [0, 2, 8, 6],
            [3, 9, 11, 5],
            [0, 6, 9, 3],
            [2, 5, 11, 8],
        ];
        out.extend_from_slice(&(orig.len() as u16).to_le_bytes());
        for f in orig {
            out.push(4);
            for ix in f {
                out.extend_from_slice(&ix.to_le_bytes());
            }
        }
        out.extend_from_slice(&2u16.to_le_bytes());
        let p0: [(u16, [u16; 4]); 6] = [
            (OUTSIDE, [0, 3, 4, 1]),
            (OUTSIDE, [6, 7, 10, 9]),
            (OUTSIDE, [0, 1, 7, 6]),
            (OUTSIDE, [3, 9, 10, 4]),
            (OUTSIDE, [0, 6, 9, 3]),
            (owners[1], [1, 4, 10, 7]),
        ];
        out.extend_from_slice(&owners[0].to_le_bytes());
        out.extend_from_slice(&(p0.len() as u16).to_le_bytes());
        for (across, f) in p0 {
            out.extend_from_slice(&across.to_le_bytes());
            out.push(4);
            for ix in f {
                out.extend_from_slice(&ix.to_le_bytes());
            }
        }
        let p1: [(u16, [u16; 4]); 6] = [
            (OUTSIDE, [1, 4, 5, 2]),
            (OUTSIDE, [7, 8, 11, 10]),
            (OUTSIDE, [1, 2, 8, 7]),
            (OUTSIDE, [4, 10, 11, 5]),
            (owners[0], [1, 7, 10, 4]),
            (OUTSIDE, [2, 5, 11, 8]),
        ];
        out.extend_from_slice(&owners[1].to_le_bytes());
        out.extend_from_slice(&(p1.len() as u16).to_le_bytes());
        for (across, f) in p1 {
            out.extend_from_slice(&across.to_le_bytes());
            out.push(4);
            for ix in f {
                out.extend_from_slice(&ix.to_le_bytes());
            }
        }
    }

    fn sample_vxm(mm: u16, split: u8, cross_split: bool) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"VXM1");
        out.extend_from_slice(&mm.to_le_bytes());
        out.push(split);
        out.push(2);
        // Frame 0 (root): 2x2x1 with lower and upper bars.
        out.extend_from_slice(&[2, 2, 1]);
        out.extend_from_slice(&4u16.to_le_bytes());
        for (idx, code) in [
            (0u32, (1u8 << 4) | 2),
            (1u32, (1u8 << 4) | 1),
            (2u32, (2u8 << 4) | 4),
            (3u32, (2u8 << 4) | 1),
        ] {
            out.extend_from_slice(&idx.to_le_bytes());
            out.push(code);
        }
        out.extend_from_slice(&2u32.to_le_bytes());
        push_bar(&mut out, 0, if cross_split { 2 } else { 1 }, 1, [0, 1]);
        push_bar(&mut out, 1, 2, 2, [2, 3]);
        // Frame 1 (segment 0): 2x1x1 bar.
        out.extend_from_slice(&[2, 1, 1]);
        out.extend_from_slice(&2u16.to_le_bytes());
        for idx in 0u32..2 {
            out.extend_from_slice(&idx.to_le_bytes());
            out.push((6u8 << 4) | 1);
        }
        out.extend_from_slice(&1u32.to_le_bytes());
        push_bar(&mut out, 0, 1, 6, [0, 1]);
        out
    }

    fn check_buffers(bufs: &[MeshBuf; look::FINISHES]) {
        for b in bufs {
            assert_eq!(b.nrm.len(), b.pos.len());
            assert_eq!(b.col.len(), b.pos.len());
            assert_eq!(b.uv.len(), b.pos.len());
            assert_eq!(b.tan.len(), b.pos.len());
            assert_eq!(b.idx.len() % 3, 0);
            assert!(b.idx.iter().all(|&i| (i as usize) < b.pos.len()));
            assert!(b.pos.iter().flatten().all(|v| v.is_finite()));
            assert!(b.nrm.iter().all(|&n| Vec3::from(n).is_normalized()));
        }
    }

    #[test]
    fn vxm_synthetic_intact_split_and_damaged_rendering() {
        let bytes = sample_vxm(100, 1, false);
        let pack = parse(&bytes, RangeUnitKind::Tank).expect("valid vxm");
        assert!(is_foundry(&pack));
        assert_eq!(
            pack.catalog_index(),
            INDEX_BASE + RangeUnitKind::Tank.index() as u8
        );
        assert_eq!(pack.cell_count(), 6);
        assert!(pack.carries_rigid(None, 2));
        assert!(!pack.carries_rigid(None, 1));
        assert!(pack.carries_rigid(Some(0), 1));
        assert!(!pack.carries_rigid(Some(0), 0));

        // Intact root and segment across all three inspection views.
        for view in [View::Mesh, View::Atlas, View::Cells] {
            for seg in [None, Some(0)] {
                let mut bufs = std::array::from_fn(|_| MeshBuf::default());
                pack.draw(seg, [0.; 3], [0.3, 0.5, 0.7], &mut bufs, |_| true, |_| 0., view);
                check_buffers(&bufs);
                assert!(bufs.iter().any(|b| !b.idx.is_empty()));
                assert!(bufs.iter().all(|b| b.scars.is_empty()));
            }
        }

        // Split draws isolate hull (y < 1) and turret (y >= 1) without cross-plane caps.
        let mut hull = std::array::from_fn(|_| MeshBuf::default());
        pack.draw(
            None,
            [0.; 3],
            [0.3, 0.5, 0.7],
            &mut hull,
            |p| p[1] < 1,
            |_| 0.,
            View::Mesh,
        );
        check_buffers(&hull);
        assert!(hull.iter().any(|b| !b.idx.is_empty()));
        assert!(hull.iter().all(|b| b.scars.is_empty()));
        assert!(hull.iter().flat_map(|b| &b.pos).all(|p| p[1] <= 1.0));

        let mut turret = std::array::from_fn(|_| MeshBuf::default());
        pack.draw(
            None,
            [0.; 3],
            [0.3, 0.5, 0.7],
            &mut turret,
            |p| p[1] >= 1,
            |_| 0.,
            View::Mesh,
        );
        check_buffers(&turret);
        assert!(turret.iter().any(|b| !b.idx.is_empty()));
        assert!(turret.iter().all(|b| b.scars.is_empty()));
        assert!(turret.iter().flat_map(|b| &b.pos).all(|p| p[1] >= 1.0));

        // Damaged model: removing (1, 0, 0) exposes a steel cut cap and denting
        // (0, 0, 0) insets its outer faces and records scars.
        let mut damaged = std::array::from_fn(|_| MeshBuf::default());
        pack.draw(
            None,
            [0.; 3],
            [0.3, 0.5, 0.7],
            &mut damaged,
            |p| p != [1, 0, 0],
            |p| if p == [0, 0, 0] { 0.5 } else { 0. },
            View::Mesh,
        );
        check_buffers(&damaged);
        assert!(!damaged[look::Finish::Plate as usize].scars.is_empty());
        assert!(!damaged[look::Finish::Steel as usize].idx.is_empty());
        assert!(!damaged[look::Finish::Steel as usize].scars.is_empty());

        // Damaged View::Cells exposes the interior neighbour face with a scar.
        let mut cells_dmg = std::array::from_fn(|_| MeshBuf::default());
        pack.draw(
            None,
            [0.; 3],
            [0.3, 0.5, 0.7],
            &mut cells_dmg,
            |p| p != [1, 0, 0],
            |_| 0.,
            View::Cells,
        );
        check_buffers(&cells_dmg);
        assert!(!cells_dmg[look::Finish::Plate as usize].scars.is_empty());

        // Empty occupancy draws nothing.
        let mut gone = std::array::from_fn(|_| MeshBuf::default());
        pack.draw(
            None,
            [0.; 3],
            [0.3, 0.5, 0.7],
            &mut gone,
            |_| false,
            |_| 0.,
            View::Mesh,
        );
        assert!(gone.iter().all(|b| b.pos.is_empty() && b.idx.is_empty()));
    }

    #[test]
    fn vxm_malformed_streams_are_rejected() {
        let valid = sample_vxm(100, 1, false);
        for n in [0, 1, 4, 5, 7, 8, 11, valid.len() / 2, valid.len() - 1] {
            assert!(parse(&valid[..n], RangeUnitKind::Tank).is_none());
        }
        let mut trailing = valid.clone();
        trailing.push(0);
        assert!(parse(&trailing, RangeUnitKind::Tank).is_none());

        let mut bad_magic = valid.clone();
        bad_magic[3] = b'2';
        assert!(parse(&bad_magic, RangeUnitKind::Tank).is_none());

        assert!(parse(&sample_vxm(0, 0, false), RangeUnitKind::Tank).is_none());
        assert!(parse(&sample_vxm(100, 2, false), RangeUnitKind::Tank).is_none());
        assert!(parse(&sample_vxm(100, 1, true), RangeUnitKind::Tank).is_none());

        let mut zero_frames = valid.clone();
        zero_frames[7] = 0;
        assert!(parse(&zero_frames, RangeUnitKind::Tank).is_none());

        let mut zero_dim = valid.clone();
        zero_dim[8] = 0;
        assert!(parse(&zero_dim, RangeUnitKind::Tank).is_none());

        // Duplicate cell index in frame 0 (cell 1 set to index 0).
        let mut dup_cell = valid.clone();
        dup_cell[18] = 0;
        assert!(parse(&dup_cell, RangeUnitKind::Tank).is_none());

        // Invalid role nibble (0) on cell 0.
        let mut bad_role = valid.clone();
        bad_role[17] = 1 << 4;
        assert!(parse(&bad_role, RangeUnitKind::Tank).is_none());

        // Invalid finish nibble (0) on cell 0.
        let mut bad_finish = valid.clone();
        bad_finish[17] = 1;
        assert!(parse(&bad_finish, RangeUnitKind::Tank).is_none());
    }

    // The railway is parametric (notably deck width and length). Its rendered
    // surface comes from the same voxel body that receives the hit, even with
    // Foundry enabled. Exercise a physical layer on all seven rail prototypes.
    fn check_procedural_rail_damage(kind: RangeUnitKind) {
        let mut unit = RangeUnit::of_kind(kind, [0; 3]);
        assert!(unit.authored_template().is_none(), "{kind:?} claims an unregistered shell");
        let body = &mut unit.body;
        let [nx, ny, nz] = [body.vol.nx, body.vol.ny, body.vol.nz].map(usize::from);
        let [x, y, z] = (0..ny)
            .rev()
            .flat_map(|y| (0..nz).flat_map(move |z| (0..nx).map(move |x| [x, y, z])))
            .find(|&[x, y, z]| body.vol.get(x, y, z))
            .expect("rail body cannot be empty");
        let render = |body: &UnitBody| {
            let mut out = std::array::from_fn(|_| MeshBuf::default());
            crate::model::unit_to_mesh(
                body, [0.2, 0.4, 0.8], (y, y + 1), [0.; 3], &mut out, None, |_| 0.,
            );
            check_buffers(&out);
            out.map(|b| (b.pos, b.idx))
        };
        let before = render(body);
        assert!(before.iter().any(|(_, idx)| !idx.is_empty()), "{kind:?} missing surface");
        assert!(body.remove(x, y, z));
        assert!(before != render(body), "{kind:?} ignored a destroyed exterior cell");
    }

    #[test]
    fn registered_foundry_models_bind_validate_and_render_damaged() {
        for kind in RangeUnitKind::ALL {
            assert_eq!(
                available(kind),
                sim_core::blast::foundry::registered(kind),
                "catalog mismatch for {kind:?}"
            );
            assert_eq!(available(kind), registered(kind), "{kind:?} missing catalog asset");
            if kind.is_rail() && !registered(kind) {
                check_procedural_rail_damage(kind);
                continue;
            }
            assert!(available(kind), "{kind:?} missing from catalog");
            let unit = RangeUnit::of_kind(kind, [0; 3]);
            let source = unit
                .authored_template()
                .expect("foundry unit missing authored_template");
            assert_eq!(sim_core::blast::foundry::kind_of(source), Some(kind));
            let pack = super::super::bound(source).expect("foundry pack failed to bind");
            let pack2 = super::super::bound(source).expect("foundry pack failed second bind");
            assert!(std::ptr::eq(pack, pack2));
            assert!(is_foundry(pack));
            assert!(matches(pack, source), "{kind:?}");
            assert!(std::ptr::eq(super::super::catalog_pack(pack.catalog_index()).unwrap(), pack));
            assert_eq!(pack.pbr_textures().is_some(), pack.is_pbr());
            if kind.fleet_tank() {
                assert!(pack.is_pbr(), "{kind:?} must remain a VXM2 PBR pack");
            }
            assert_eq!(pack.catalog_index(), INDEX_BASE + kind.index() as u8);
            assert!(pack.matches(&unit.body), "{kind:?} pack mismatch");
            assert!(!pack.title.is_empty() && !pack.callsign.is_empty());

            // Verify every frame renders intact, damaged, and as a sparse fragment.
            for frame in 0..pack.groups.len() {
                let seg = frame.checked_sub(1);
                let rigid = &pack.groups[frame];
                let sample = rigid.cells[rigid.cells.len() / 2].0;

                if pack.is_pbr() {
                    use crate::model::pbr_cut::Surface;
                    let draw = |damaged: bool, selected: Option<&[Cell]>| {
                        pack.pbr_surfaces(seg, [0.; 3], [0.2, 0.4, 0.8],
                            |p| if selected.is_some() { p == sample } else { !damaged || p != sample },
                            |_| 0., selected).map(|(surface, buf)| {
                                assert!(buf.idx.iter().all(|&i| (i as usize) < buf.pos.len()));
                                assert!(buf.pos.iter().flatten().all(|v| v.is_finite()));
                                surface
                            }).collect::<Vec<_>>()
                    };
                    let intact = draw(false, None);
                    assert!(intact.contains(&Surface::Shell(pack.catalog_index())));
                    assert!(!intact.contains(&Surface::Cut));
                    assert!(intact.iter().all(|&s| {
                        s == Surface::Shell(pack.catalog_index())
                            || s == Surface::Energy(pack.catalog_index())
                    }));
                    assert!(draw(true, None).contains(&Surface::Cut));
                    assert!(draw(true, Some(&[sample])).contains(&Surface::Cut));
                    continue;
                }
                let mut intact = std::array::from_fn(|_| MeshBuf::default());
                pack.draw(
                    seg,
                    [0.; 3],
                    [0.2, 0.4, 0.8],
                    &mut intact,
                    |_| true,
                    |_| 0.,
                    View::Mesh,
                );
                check_buffers(&intact);
                assert!(intact.iter().any(|b| !b.idx.is_empty()), "{kind:?} frame {frame}");

                let mut damaged = std::array::from_fn(|_| MeshBuf::default());
                pack.draw(
                    seg,
                    [0.; 3],
                    [0.2, 0.4, 0.8],
                    &mut damaged,
                    |p| p != sample,
                    |p| if p[0] == sample[0] { 0.35 } else { 0. },
                    View::Mesh,
                );
                check_buffers(&damaged);

                let mut dense_frag = std::array::from_fn(|_| MeshBuf::default());
                let mut sparse_frag = std::array::from_fn(|_| MeshBuf::default());
                pack.draw_selected(
                    seg,
                    [0.; 3],
                    [0.2, 0.4, 0.8],
                    &mut dense_frag,
                    |p| p == sample,
                    |_| 0.25,
                    View::Mesh,
                    None,
                );
                pack.draw_selected(
                    seg,
                    [0.; 3],
                    [0.2, 0.4, 0.8],
                    &mut sparse_frag,
                    |p| p == sample,
                    |_| 0.25,
                    View::Mesh,
                    Some(&[sample]),
                );
                check_buffers(&dense_frag);
                for (a, b) in dense_frag.iter().zip(sparse_frag.iter()) {
                    assert_eq!(a.idx, b.idx);
                    assert_eq!(a.pos, b.pos);
                }
            }

            // Confirm mismatching metadata is rejected by matches().
            let mut mutated = parse(&load_bytes(kind, 0).unwrap(), kind).unwrap();
            mutated.mm = mutated.mm.wrapping_add(1).max(1);
            assert!(!mutated.matches(&unit.body));
            mutated.mm = unit.body.mm;
            mutated.turret_y = if unit.body.turret_y == 0 { 1 } else { 0 };
            assert!(!mutated.matches(&unit.body));
            mutated.turret_y = unit.body.turret_y;
            mutated.groups[0].cells[0].1 ^= 0x10;
            assert!(!mutated.matches(&unit.body));
        }

        // Verify SkobaDrone sub-forms (1 = compact, 2 = cargo) bind, register in catalog_pack,
        // and render intact/damaged/sparse cleanly for both VXM1 and VXM2 packs.
        for form in [1u8, 2u8] {
            assert!(available_variant(RangeUnitKind::SkobaDrone, form));
            let source = sim_core::blast::foundry::skoba_template(form)
                .expect("SkobaDrone variant template");
            assert_eq!(
                sim_core::blast::foundry::variant_of(source),
                Some((RangeUnitKind::SkobaDrone, form))
            );
            let pack = super::super::bound(source).expect("SkobaDrone variant pack");
            let expected_idx = variant_index(RangeUnitKind::SkobaDrone, form).unwrap();
            assert_eq!(pack.catalog_index(), expected_idx);
            assert!(std::ptr::eq(
                super::super::catalog_pack(expected_idx).unwrap(),
                pack
            ));
            assert!(matches(pack, source), "SkobaDrone form {form} match");
            assert_eq!(pack.pbr_textures().is_some(), pack.is_pbr());
            let rigid = &pack.groups[0];
            let sample = rigid.cells[rigid.cells.len() / 2].0;
            if pack.is_pbr() {
                use crate::model::pbr_cut::Surface;
                let intact: Vec<_> = pack
                    .pbr_surfaces(None, [0.; 3], [0.2, 0.4, 0.8], |_| true, |_| 0., None)
                    .map(|(s, _)| s)
                    .collect();
                assert!(intact.contains(&Surface::Shell(expected_idx)));
                assert!(!intact.contains(&Surface::Cut));
                let damaged: Vec<_> = pack
                    .pbr_surfaces(
                        None,
                        [0.; 3],
                        [0.2, 0.4, 0.8],
                        |p| p != sample,
                        |_| 0.,
                        None,
                    )
                    .map(|(s, _)| s)
                    .collect();
                assert!(damaged.contains(&Surface::Cut));
                let sparse: Vec<_> = pack
                    .pbr_surfaces(
                        None,
                        [0.; 3],
                        [0.2, 0.4, 0.8],
                        |p| p == sample,
                        |_| 0.,
                        Some(&[sample]),
                    )
                    .map(|(s, _)| s)
                    .collect();
                assert!(sparse.contains(&Surface::Cut));
            } else {
                let mut intact = std::array::from_fn(|_| MeshBuf::default());
                pack.draw(None, [0.; 3], [0.2, 0.4, 0.8], &mut intact, |_| true, |_| 0., View::Mesh);
                check_buffers(&intact);
                assert!(intact.iter().any(|b| !b.idx.is_empty()));
            }
        }
        assert_eq!(permanent_pack_ktx2_bytes(), 0);
        let _ = release_staged_pbr_ktx2();
        assert_eq!(staged_pbr_ktx2_bytes(), 0);
    }

    #[test]
    fn bound_foundry_packs_evict_permanent_ktx2_blobs_and_reload_on_demand() {
        let tpl = sim_core::blast::foundry::template(RangeUnitKind::Tank)
            .expect("foundry Tank template");
        let pack = super::super::bound(tpl).expect("foundry Tank pack");
        let tex = pack.pbr_textures().expect("foundry Tank PBR textures");
        assert!(tex.burned_orm.is_some(), "Tank expected VXM2 v2/v3 BC pack");
        assert!(tex.has_evicted_ktx2(), "permanent Pack must evict KTX2 blobs");
        assert_eq!(tex.resident_ktx2_bytes(), 0);
        assert_eq!(permanent_pack_ktx2_bytes(), 0);
        assert!(
            tex.emissive_qoi.as_ref().is_some_and(|e| !e.is_empty()),
            "compact 256x256 emissive QOI header/data stays available"
        );

        let _ = release_staged_pbr_ktx2();
        assert_eq!(staged_pbr_ktx2_bytes(), 0);

        let reloaded = take_or_reload_pbr_ktx2(tex).expect("on-demand KTX2 reload");
        assert!(reloaded.byte_len() > 1024 * 1024, "expected multi-MB BC/KTX2 payload");
        assert!(!reloaded.albedo.is_empty());
        assert!(!reloaded.normal.is_empty());
        assert!(!reloaded.orm.is_empty());
        assert!(!reloaded.burned_orm.is_empty());
        assert_eq!(permanent_pack_ktx2_bytes(), 0);
        assert_eq!(staged_pbr_ktx2_bytes(), 0);
    }

    #[test]
    fn post_startup_load_variant_never_leaks_into_staged_ktx2() {
        let _ = release_staged_pbr_ktx2();
        assert_eq!(staged_pbr_ktx2_bytes(), 0);

        let tpl = sim_core::blast::foundry::template(RangeUnitKind::Tank)
            .expect("foundry Tank template");
        let fresh = load_variant(RangeUnitKind::Tank, 0, tpl).expect("post-release load_variant");
        let tex = fresh.pbr_textures().expect("Tank PBR textures");
        assert!(tex.has_evicted_ktx2());
        assert_eq!(tex.resident_ktx2_bytes(), 0);
        assert_eq!(
            staged_pbr_ktx2_bytes(),
            0,
            "post-startup load_variant must drop KTX2 blobs instead of leaking into STAGED_KTX2"
        );
        assert_eq!(permanent_pack_ktx2_bytes(), 0);

        let reloaded =
            take_or_reload_pbr_ktx2_by_index(fresh.index).expect("stream reload after release");
        assert!(reloaded.byte_len() > 1024 * 1024);
        assert_eq!(staged_pbr_ktx2_bytes(), 0);
    }
}
