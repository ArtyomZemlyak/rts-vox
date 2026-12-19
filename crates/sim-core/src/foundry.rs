//! Foundry body catalog, physical validation, template cache and spawn hook.
//! Registered kinds load independently from data/asset-studio/foundry without
//! falling back to or mixing with legacy stock geometry.

use super::RangeUnit;
use modding::foundry::{Body, Grid};
use modding::range::RangeUnitKind;
use std::sync::{Arc, OnceLock};
use voxel::topo::joints::Joints;
use voxel::topo::unit::CoreBufs;
use voxel::unit::{Attach, Leg, Part, UnitBody, WeaponPath, MAX_WEAPON_PATHS};

struct Entry {
    template: Arc<UnitBody>,
    fuel: Option<[u8; 3]>,
    plan: Vec<(usize, Arc<Joints>)>,
}

static MODELS: [OnceLock<Entry>; RangeUnitKind::COUNT] =
    [const { OnceLock::new() }; RangeUnitKind::COUNT];
static SKOBA_VARIANTS: [OnceLock<Entry>; 2] = [const { OnceLock::new() }; 2];

pub fn registered(kind: RangeUnitKind) -> bool {
    macro_rules! foundry_models {
        ($($unit:ident),* $(,)?) => {{
            #[allow(unreachable_patterns)]
            match kind {
                $(RangeUnitKind::$unit => true,)*
                _ => false,
            }
        }};
    }
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../data/asset-studio/foundry/catalog.in"
    ))
}

fn raw_body(kind: RangeUnitKind) -> Option<&'static str> {
    macro_rules! foundry_models {
        ($($unit:ident),* $(,)?) => {{
            #[allow(unreachable_patterns)]
            match kind {
                $(RangeUnitKind::$unit => Some(include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../data/asset-studio/foundry/",
                    stringify!($unit),
                    "/body.json"
                ))),)*
                _ => None,
            }
        }};
    }
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../data/asset-studio/foundry/catalog.in"
    ))
}

const CATALOG_FINGERPRINT_VERSION: u32 = 2;
const CATALOG_FINGERPRINT_DOMAIN: &[u8] = b"rts-vox.foundry.catalog";
const PLAN_DIGEST_DOMAIN: &[u8] = b"rts-vox.foundry.plan";
const RECORD_KIND: u8 = 1;
const RECORD_VARIANT: u8 = 2;
const RECORD_PLAN: u8 = 3;
const RECORD_VARIANT_PLAN: u8 = 4;
const SKOBA_VARIANT_NAMES: [&str; 2] = ["SkobaDrone:compact", "SkobaDrone:cargo"];
const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

static CATALOG_FINGERPRINT: OnceLock<u64> = OnceLock::new();

/// Deterministic once-per-process domain fingerprint of the compiled Foundry
/// body catalog (kind names, `body.json` bytes via `raw_body`, compiled joint
/// plan digests, and registered `SkobaDrone` compact/cargo variant bodies and
/// plans), used to guard Foundry snapshot restore against physically
/// incompatible geometry or joint-compiler changes.
pub fn catalog_fingerprint() -> u64 {
    *CATALOG_FINGERPRINT.get_or_init(compute_catalog_fingerprint)
}

fn catalog_name(kind: RangeUnitKind) -> Option<&'static str> {
    macro_rules! foundry_models {
        ($($unit:ident),* $(,)?) => {{
            #[allow(unreachable_patterns)]
            match kind {
                $(RangeUnitKind::$unit => Some(stringify!($unit)),)*
                _ => None,
            }
        }};
    }
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../data/asset-studio/foundry/catalog.in"
    ))
}

fn fnv_write(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h = (h ^ u64::from(b)).wrapping_mul(FNV_PRIME);
    }
    h
}

fn fnv_len_bytes(h: u64, bytes: &[u8]) -> u64 {
    let h = fnv_write(h, &(bytes.len() as u64).to_le_bytes());
    fnv_write(h, bytes)
}

fn fingerprint_records<'a>(
    version: u32,
    records: impl IntoIterator<Item = (u8, &'a str, &'a [u8])>,
) -> u64 {
    let mut h = fnv_len_bytes(FNV_OFFSET, CATALOG_FINGERPRINT_DOMAIN);
    h = fnv_write(h, &version.to_le_bytes());
    let mut count = 0u64;
    for (tag, name, body) in records {
        h = fnv_write(h, &[tag]);
        h = fnv_len_bytes(h, name.as_bytes());
        h = fnv_len_bytes(h, body);
        count += 1;
    }
    fnv_write(h, &count.to_le_bytes())
}

fn plan_digest(plan: &[(usize, Arc<Joints>)]) -> [u8; 8] {
    let mut h = fnv_len_bytes(FNV_OFFSET, PLAN_DIGEST_DOMAIN);
    h = fnv_write(h, &(plan.len() as u64).to_le_bytes());
    for (frame, j) in plan {
        h = fnv_write(h, &(*frame as u64).to_le_bytes());
        h = fnv_write(h, &[u8::from(j.release_base), u8::from(j.has_seams())]);
        match j.mount_parent {
            Some(p) => {
                h = fnv_write(h, &[1, p]);
            }
            None => {
                h = fnv_write(h, &[0]);
            }
        }
        h = fnv_write(h, &j.mount_min.to_le_bytes());
        let names = j.names();
        h = fnv_write(h, &(names.len() as u64).to_le_bytes());
        for name in names {
            h = fnv_len_bytes(h, name.as_bytes());
        }
        let pins = j.pins();
        h = fnv_write(h, &(pins.len() as u64).to_le_bytes());
        for &(cell, axis) in pins {
            h = fnv_write(h, &[cell[0], cell[1], cell[2], axis]);
        }
        let mount = j.mount();
        h = fnv_write(h, &(mount.len() as u64).to_le_bytes());
        for &(parent_cell, child_cell) in mount {
            h = fnv_write(
                h,
                &[
                    parent_cell[0],
                    parent_cell[1],
                    parent_cell[2],
                    child_cell[0],
                    child_cell[1],
                    child_cell[2],
                ],
            );
        }
        let drive = j.drive();
        h = fnv_write(h, &(drive.len() as u64).to_le_bytes());
        for gear in drive {
            h = fnv_len_bytes(h, gear.name().as_bytes());
            h = fnv_write(h, &gear.total().to_le_bytes());
        }
    }
    h.to_le_bytes()
}

fn compute_catalog_fingerprint() -> u64 {
    compute_catalog_fingerprint_with_variants(raw_skoba_variants())
}

fn compute_catalog_fingerprint_with(
    variants: Option<[&str; 2]>,
    variant_plans: Option<[[u8; 8]; 2]>,
) -> u64 {
    let mut kind_plans: Vec<(&'static str, [u8; 8])> = Vec::new();
    let mut records: Vec<(u8, &str, &[u8])> = Vec::new();
    for kind in RangeUnitKind::ALL {
        if let (Some(name), Some(raw), Some(compiled)) =
            (catalog_name(kind), raw_body(kind), plan(kind))
        {
            records.push((RECORD_KIND, name, raw.as_bytes()));
            kind_plans.push((name, plan_digest(compiled)));
        }
    }
    for (name, digest) in &kind_plans {
        records.push((RECORD_PLAN, name, digest.as_slice()));
    }
    if let Some([compact, cargo]) = variants {
        records.push((RECORD_VARIANT, SKOBA_VARIANT_NAMES[0], compact.as_bytes()));
        records.push((RECORD_VARIANT, SKOBA_VARIANT_NAMES[1], cargo.as_bytes()));
    }
    if let Some([ref compact_plan, ref cargo_plan]) = variant_plans {
        records.push((
            RECORD_VARIANT_PLAN,
            SKOBA_VARIANT_NAMES[0],
            compact_plan.as_slice(),
        ));
        records.push((
            RECORD_VARIANT_PLAN,
            SKOBA_VARIANT_NAMES[1],
            cargo_plan.as_slice(),
        ));
    }
    fingerprint_records(CATALOG_FINGERPRINT_VERSION, records)
}

fn compute_catalog_fingerprint_with_variants(variants: Option<[&str; 2]>) -> u64 {
    let variant_plans = if variants.is_some() && variants == raw_skoba_variants() {
        Some([
            plan_digest(skoba_plan(1).expect("registered SkobaDrone compact plan")),
            plan_digest(skoba_plan(2).expect("registered SkobaDrone cargo plan")),
        ])
    } else {
        None
    };
    compute_catalog_fingerprint_with(variants, variant_plans)
}

#[cfg(test)]
mod fingerprint_tests {
    use super::*;

    #[test]
    fn catalog_fingerprint_is_deterministic_and_covers_registered_kinds() {
        let first = catalog_fingerprint();
        let second = catalog_fingerprint();
        assert_eq!(first, second);
        assert_eq!(first, compute_catalog_fingerprint());

        let mut kind_plans = Vec::new();
        let mut records = Vec::new();
        for kind in RangeUnitKind::ALL {
            assert_eq!(registered(kind), catalog_name(kind).is_some());
            assert_eq!(registered(kind), raw_body(kind).is_some());
            if let (Some(name), Some(raw), Some(compiled)) =
                (catalog_name(kind), raw_body(kind), plan(kind))
            {
                records.push((RECORD_KIND, name, raw.as_bytes()));
                kind_plans.push((name, plan_digest(compiled)));
            }
        }
        for (name, digest) in &kind_plans {
            records.push((RECORD_PLAN, *name, digest.as_slice()));
        }
        assert_eq!(
            registered(RangeUnitKind::SkobaDrone),
            raw_skoba_variants().is_some()
        );
        let variant_plans = raw_skoba_variants().map(|_| {
            [
                plan_digest(skoba_plan(1).expect("compact plan")),
                plan_digest(skoba_plan(2).expect("cargo plan")),
            ]
        });
        if let Some([compact, cargo]) = raw_skoba_variants() {
            records.push((RECORD_VARIANT, SKOBA_VARIANT_NAMES[0], compact.as_bytes()));
            records.push((RECORD_VARIANT, SKOBA_VARIANT_NAMES[1], cargo.as_bytes()));
        }
        if let Some([ref compact_plan, ref cargo_plan]) = variant_plans {
            records.push((
                RECORD_VARIANT_PLAN,
                SKOBA_VARIANT_NAMES[0],
                compact_plan.as_slice(),
            ));
            records.push((
                RECORD_VARIANT_PLAN,
                SKOBA_VARIANT_NAMES[1],
                cargo_plan.as_slice(),
            ));
        }
        assert_eq!(
            first,
            fingerprint_records(CATALOG_FINGERPRINT_VERSION, records.iter().copied())
        );
    }

    #[test]
    fn catalog_fingerprint_plan_digest_tracks_compiled_joints() {
        let mut v = voxel::topo::unit::UnitVol::new(3, 1, 1);
        for x in 0..3 {
            v.set(x, 0, 0, true);
        }
        let make = |mount: Vec<([u8; 3], [u8; 3])>,
                    mount_min: u16,
                    mount_parent: Option<u8>,
                    release_base: bool,
                    pins: Vec<([u8; 3], u8)>,
                    drive: &[&str]| {
            let mut j = Joints::bind(
                &v,
                vec!["hull".into(), "track".into()],
                vec![0, 0, 1],
                pins,
                mount,
            )
            .unwrap();
            j.mount_min = mount_min;
            j.mount_parent = mount_parent;
            j.release_base = release_base;
            if !drive.is_empty() {
                let names: Vec<String> = drive.iter().map(|s| (*s).into()).collect();
                j.bind_drive(&v, &names).unwrap();
            }
            plan_digest(&[(1, Arc::new(j))])
        };

        let base = make(
            vec![([0, 0, 0], [0, 0, 0])],
            1,
            Some(0),
            false,
            vec![([1, 0, 0], 0)],
            &["track"],
        );
        assert_ne!(
            base,
            make(
                vec![([0, 0, 0], [1, 0, 0])],
                1,
                Some(0),
                false,
                vec![([1, 0, 0], 0)],
                &["track"],
            )
        );
        assert_ne!(
            base,
            make(
                vec![([0, 0, 0], [0, 0, 0])],
                2,
                Some(0),
                false,
                vec![([1, 0, 0], 0)],
                &["track"],
            )
        );
        assert_ne!(
            base,
            make(
                vec![([0, 0, 0], [0, 0, 0])],
                1,
                Some(1),
                false,
                vec![([1, 0, 0], 0)],
                &["track"],
            )
        );
        assert_ne!(
            base,
            make(
                vec![([0, 0, 0], [0, 0, 0])],
                1,
                Some(0),
                true,
                vec![([1, 0, 0], 0)],
                &["track"],
            )
        );
        assert_ne!(
            base,
            make(
                vec![([0, 0, 0], [0, 0, 0])],
                1,
                Some(0),
                false,
                vec![],
                &["track"],
            )
        );
        assert_ne!(
            base,
            make(
                vec![([0, 0, 0], [0, 0, 0])],
                1,
                Some(0),
                false,
                vec![([1, 0, 0], 0)],
                &[],
            )
        );

        let alt = make(
            vec![([0, 0, 0], [0, 0, 0])],
            2,
            Some(0),
            false,
            vec![([1, 0, 0], 0)],
            &["track"],
        );
        assert_ne!(
            compute_catalog_fingerprint_with(None, Some([base, base])),
            compute_catalog_fingerprint_with(None, Some([alt, base]))
        );
    }

    #[test]
    fn catalog_fingerprint_detects_version_name_body_and_variant_changes() {
        let base = fingerprint_records(1, [(RECORD_KIND, "Tank", b"{\"v\":1}".as_slice())]);
        let diff_version =
            fingerprint_records(2, [(RECORD_KIND, "Tank", b"{\"v\":1}".as_slice())]);
        let diff_name =
            fingerprint_records(1, [(RECORD_KIND, "Crawler", b"{\"v\":1}".as_slice())]);
        let diff_body =
            fingerprint_records(1, [(RECORD_KIND, "Tank", b"{\"v\":2}".as_slice())]);
        let with_variant = fingerprint_records(
            1,
            [
                (RECORD_KIND, "Tank", b"{\"v\":1}".as_slice()),
                (RECORD_VARIANT, SKOBA_VARIANT_NAMES[0], b"{\"v\":1}".as_slice()),
            ],
        );
        assert_ne!(base, diff_version);
        assert_ne!(base, diff_name);
        assert_ne!(base, diff_body);
        assert_ne!(base, with_variant);
    }

    #[test]
    fn catalog_fingerprint_non_regression_on_skoba_variant_byte_changes() {
        let without = compute_catalog_fingerprint_with_variants(None);
        let synth_base = compute_catalog_fingerprint_with_variants(Some([
            "{\"skoba\":\"compact\"}",
            "{\"skoba\":\"cargo\"}",
        ]));
        let synth_compact_changed = compute_catalog_fingerprint_with_variants(Some([
            "{\"skoba\":\"compact\"} ",
            "{\"skoba\":\"cargo\"}",
        ]));
        let synth_cargo_changed = compute_catalog_fingerprint_with_variants(Some([
            "{\"skoba\":\"compact\"}",
            "{\"skoba\":\"cargo\"} ",
        ]));
        assert_ne!(without, synth_base);
        assert_ne!(synth_base, synth_compact_changed);
        assert_ne!(synth_base, synth_cargo_changed);
        assert_ne!(synth_compact_changed, synth_cargo_changed);

        if let Some([compact, cargo]) = raw_skoba_variants() {
            let live = catalog_fingerprint();
            assert_eq!(live, compute_catalog_fingerprint_with_variants(Some([compact, cargo])));
            assert_ne!(live, without);
            let mut alt_compact = compact.to_owned();
            alt_compact.push(' ');
            let mut alt_cargo = cargo.to_owned();
            alt_cargo.push(' ');
            assert_ne!(
                live,
                compute_catalog_fingerprint_with_variants(Some([alt_compact.as_str(), cargo]))
            );
            assert_ne!(
                live,
                compute_catalog_fingerprint_with_variants(Some([compact, alt_cargo.as_str()]))
            );
            if compact != cargo {
                assert_ne!(
                    live,
                    compute_catalog_fingerprint_with_variants(Some([cargo, compact]))
                );
            }
        } else {
            assert_eq!(catalog_fingerprint(), without);
        }
    }
}

/// Raw `body.json` sources for registered `SkobaDrone` compact (form 1) and cargo (form 2) variants.
pub fn raw_skoba_variants() -> Option<[&'static str; 2]> {
    macro_rules! pick_skoba {
        () => {
            None
        };
        (SkobaDrone $(, $rest:ident)*) => {
            Some([
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../data/asset-studio/foundry/SkobaDrone/compact/body.json"
                )),
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../data/asset-studio/foundry/SkobaDrone/cargo/body.json"
                )),
            ])
        };
        ($other:ident $(, $rest:ident)*) => {
            pick_skoba!($($rest),*)
        };
    }
    macro_rules! foundry_models {
        ($($unit:ident),* $(,)?) => {
            pick_skoba!($($unit),*)
        };
    }
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../data/asset-studio/foundry/catalog.in"
    ))
}

fn raw_skoba_variant(form: u8) -> Option<&'static str> {
    let [compact, cargo] = raw_skoba_variants()?;
    match form {
        1 => Some(compact),
        2 => Some(cargo),
        _ => None,
    }
}

pub fn variant_of(template: &Arc<UnitBody>) -> Option<(RangeUnitKind, u8)> {
    for kind in RangeUnitKind::ALL {
        if let Some(entry) = MODELS[kind.index()].get() {
            if Arc::ptr_eq(&entry.template, template) {
                return Some((kind, 0));
            }
        }
    }
    for (idx, slot) in SKOBA_VARIANTS.iter().enumerate() {
        if let Some(entry) = slot.get() {
            if Arc::ptr_eq(&entry.template, template) {
                return Some((RangeUnitKind::SkobaDrone, (idx + 1) as u8));
            }
        }
    }
    None
}

pub fn kind_of(template: &Arc<UnitBody>) -> Option<RangeUnitKind> {
    variant_of(template).map(|(kind, _)| kind)
}

pub fn template(kind: RangeUnitKind) -> Option<&'static Arc<UnitBody>> {
    entry(kind).map(|e| &e.template)
}

pub fn skoba_template(form: u8) -> Option<&'static Arc<UnitBody>> {
    skoba_entry(form).map(|e| &e.template)
}

/// Export the compiled Foundry rest body, mechanical joint plan, and per-frame
/// authored retention rules for a registered kind.
pub fn export_joints(
    kind: RangeUnitKind,
) -> Option<(
    &'static Arc<UnitBody>,
    &'static [(usize, Arc<Joints>)],
    Vec<Vec<(String, String, u16)>>,
)> {
    let raw = raw_body(kind)?;
    let entry = entry(kind)?;
    let def = modding::foundry::parse(kind, raw)
        .unwrap_or_else(|err| panic!("foundry model failed: {err}"));
    let retention = def.frames.into_iter().map(|g| g.retention).collect();
    Some((&entry.template, entry.plan.as_slice(), retention))
}

/// Validate an authored `body.json` without caching, returning a standalone `UnitBody` with joints bound.
pub fn preflight(kind: RangeUnitKind, raw: &str) -> Result<UnitBody, String> {
    let entry = load(kind, raw)?;
    let mut body = (*entry.template).clone();
    for (frame, joints) in entry.plan {
        if frame == 0 {
            body.joints = Some(joints);
        } else if let Some(seg) = body.segments.get_mut(frame - 1) {
            seg.body.joints = Some(joints);
        } else {
            return Err(format!("{kind:?}: foundry plan frame {frame} out of range"));
        }
    }
    Ok(body)
}

/// Validate an authored `SkobaDrone` variant (`1` = compact, `2` = cargo) against base form 0 without caching.
pub fn preflight_skoba_variant(
    base: &UnitBody,
    form: u8,
    raw: &str,
) -> Result<UnitBody, String> {
    if !matches!(form, 1 | 2) {
        return Err(format!(
            "SkobaDrone: invalid variant form {form} (expected 1 or 2)"
        ));
    }
    let entry = load(RangeUnitKind::SkobaDrone, raw)?;
    validate_skoba_variant(base, &entry.template, form)?;
    let mut body = (*entry.template).clone();
    for (frame, joints) in entry.plan {
        if frame == 0 {
            body.joints = Some(joints);
        } else if let Some(seg) = body.segments.get_mut(frame - 1) {
            seg.body.joints = Some(joints);
        } else {
            return Err(format!(
                "SkobaDrone: foundry variant {form} plan frame {frame} out of range"
            ));
        }
    }
    Ok(body)
}

pub(super) fn spawn(kind: RangeUnitKind, at: [i32; 3]) -> Option<RangeUnit> {
    let entry = entry(kind)?;
    let mut unit = RangeUnit::with_body(kind, at, (*entry.template).clone());
    unit.authored_template = Some(Arc::clone(&entry.template));
    unit.authored_fuel = entry.fuel;
    Some(unit)
}

pub(super) fn plan(kind: RangeUnitKind) -> Option<&'static [(usize, Arc<Joints>)]> {
    entry(kind).map(|e| e.plan.as_slice())
}

pub(super) fn skoba_plan(form: u8) -> Option<&'static [(usize, Arc<Joints>)]> {
    skoba_entry(form).map(|e| e.plan.as_slice())
}

pub(super) fn skoba_variant(
    form: u8,
) -> Option<(&'static Arc<UnitBody>, Option<[u8; 3]>, &'static [(usize, Arc<Joints>)])> {
    let e = skoba_entry(form)?;
    Some((&e.template, e.fuel, e.plan.as_slice()))
}

fn entry(kind: RangeUnitKind) -> Option<&'static Entry> {
    let raw = raw_body(kind)?;
    Some(MODELS[kind.index()].get_or_init(|| {
        load(kind, raw).unwrap_or_else(|err| panic!("foundry model failed: {err}"))
    }))
}

fn skoba_entry(form: u8) -> Option<&'static Entry> {
    match form {
        0 => entry(RangeUnitKind::SkobaDrone),
        1 | 2 => {
            let raw = raw_skoba_variant(form)?;
            let base = entry(RangeUnitKind::SkobaDrone)?;
            Some(SKOBA_VARIANTS[usize::from(form - 1)].get_or_init(|| {
                load_skoba_variant(base, form, raw)
                    .unwrap_or_else(|err| panic!("foundry skoba variant {form} failed: {err}"))
            }))
        }
        _ => None,
    }
}

fn load(kind: RangeUnitKind, raw: &str) -> Result<Entry, String> {
    let def = modding::foundry::parse(kind, raw)
        .map_err(|err| format!("{kind:?}: parse body.json failed: {err}"))?;
    let body = build_body(kind, &def)?;
    let plan = super::assembly::foundry_plan(&body, &def)
        .map_err(|err| format!("{kind:?}: foundry_plan failed: {err}"))?;
    Ok(Entry {
        template: Arc::new(body),
        fuel: def.fuel,
        plan,
    })
}

fn load_skoba_variant(base: &Entry, form: u8, raw: &str) -> Result<Entry, String> {
    let variant = load(RangeUnitKind::SkobaDrone, raw)?;
    validate_skoba_variant(&base.template, &variant.template, form)?;
    Ok(variant)
}

fn validate_skoba_variant(
    base: &UnitBody,
    variant: &UnitBody,
    form: u8,
) -> Result<(), String> {
    if !base.segments.is_empty() {
        return Err(format!(
            "SkobaDrone: base form 0 must have no segments (found {})",
            base.segments.len()
        ));
    }
    if !variant.segments.is_empty() {
        return Err(format!(
            "SkobaDrone: variant form {form} must have no segments (found {})",
            variant.segments.len()
        ));
    }
    if variant.mm != base.mm {
        return Err(format!(
            "SkobaDrone: variant form {form} mm {} != base mm {}",
            variant.mm, base.mm
        ));
    }
    let base_size = [base.vol.nx, base.vol.ny, base.vol.nz];
    let var_size = [variant.vol.nx, variant.vol.ny, variant.vol.nz];
    if var_size != base_size {
        return Err(format!(
            "SkobaDrone: variant form {form} size {var_size:?} != base size {base_size:?}"
        ));
    }
    if variant.core != base.core || variant.core_size != base.core_size {
        return Err(format!(
            "SkobaDrone: variant form {form} core {:?} (side {}) != base core {:?} (side {})",
            variant.core, variant.core_size, base.core, base.core_size
        ));
    }
    let base_solids = base.solid_count();
    let var_solids = variant.solid_count();
    if var_solids != base_solids {
        return Err(format!(
            "SkobaDrone: variant form {form} solid count {var_solids} != base solid count {base_solids}"
        ));
    }
    Ok(())
}

fn part_of_nibble(nibble: u8) -> Option<Part> {
    match nibble {
        1 => Some(Part::Armour),
        2 => Some(Part::Core),
        3 => Some(Part::Engine),
        4 => Some(Part::Weapon),
        5 => Some(Part::Sensor),
        _ => None,
    }
}

fn build_grid(
    kind: RangeUnitKind,
    frame_id: usize,
    grid: &Grid,
    mm: u16,
    core_size: u8,
) -> Result<UnitBody, String> {
    let [nx, ny, nz] = grid.size;
    if nx == 0 || ny == 0 || nz == 0 {
        return Err(format!(
            "{kind:?}: frame {frame_id} has zero dimension {:?}",
            grid.size
        ));
    }
    let (w, h, d) = (usize::from(nx), usize::from(ny), usize::from(nz));
    let total = w * h * d;
    let cells = modding::foundry::decode(&grid.cells)
        .map_err(|err| format!("{kind:?}: frame {frame_id} cells decode failed: {err}"))?;
    if cells.len() != total {
        return Err(format!(
            "{kind:?}: frame {frame_id} cells len {} != volume {} ({:?})",
            cells.len(),
            total,
            grid.size
        ));
    }
    let owners = modding::foundry::decode(&grid.owners)
        .map_err(|err| format!("{kind:?}: frame {frame_id} owners decode failed: {err}"))?;
    if grid.names.is_empty() {
        return Err(format!("{kind:?}: frame {frame_id} names must not be empty"));
    }
    if grid.names.len() > usize::from(u8::MAX) + 1 {
        return Err(format!(
            "{kind:?}: frame {frame_id} has {} member names (max 256)",
            grid.names.len()
        ));
    }

    let mut body = UnitBody::new_scaled(nx, ny, nz, core_size, mm);
    let mut live = 0usize;
    for z in 0..d {
        for y in 0..h {
            let row = (z * h + y) * w;
            for x in 0..w {
                let code = cells[row + x];
                if code == 0 {
                    continue;
                }
                let role = code & 0x0F;
                let Some(part) = part_of_nibble(role) else {
                    return Err(format!(
                        "{kind:?}: frame {frame_id} invalid cell role {role} (byte 0x{code:02x}) at ({x}, {y}, {z})"
                    ));
                };
                body.set(x, y, z, part);
                let mat = code >> 4;
                if mat != 0 {
                    body.set_finish(x, y, z, mat);
                }
                live += 1;
            }
        }
    }
    if live == 0 {
        return Err(format!("{kind:?}: frame {frame_id} has no live cells"));
    }
    if owners.len() != live {
        return Err(format!(
            "{kind:?}: frame {frame_id} owners len {} != live cells {live}",
            owners.len()
        ));
    }
    let name_count = grid.names.len();
    if let Some((idx, &owner)) = owners
        .iter()
        .enumerate()
        .find(|(_, &owner)| usize::from(owner) >= name_count)
    {
        return Err(format!(
            "{kind:?}: frame {frame_id} owner index {owner} at live cell {idx} >= names len {name_count}"
        ));
    }
    if grid.barrels.len() > MAX_WEAPON_PATHS {
        return Err(format!(
            "{kind:?}: frame {frame_id} has {} barrels (max {MAX_WEAPON_PATHS})",
            grid.barrels.len()
        ));
    }
    for (bi, &(min, max, axis)) in grid.barrels.iter().enumerate() {
        if axis >= 3 {
            return Err(format!(
                "{kind:?}: frame {frame_id} barrel {bi} invalid axis {axis}"
            ));
        }
        if !(0..3).all(|a| min[a] < max[a] && max[a] <= grid.size[a]) {
            return Err(format!(
                "{kind:?}: frame {frame_id} barrel {bi} bounds {min:?}..{max:?} exceed {:?}",
                grid.size
            ));
        }
        body.push_weapon_path(WeaponPath { min, max, axis });
    }
    Ok(body)
}

fn build_body(kind: RangeUnitKind, def: &Body) -> Result<UnitBody, String> {
    let expected_kind = format!("{kind:?}");
    if def.kind != expected_kind {
        return Err(format!(
            "{kind:?}: body kind {:?} does not match expected {:?}",
            def.kind, expected_kind
        ));
    }
    if def.mm == 0 {
        return Err(format!("{kind:?}: cell size mm must be > 0"));
    }
    let Some(root_def) = def.frames.first() else {
        return Err(format!("{kind:?}: frames must not be empty"));
    };
    if def.frames.len() > usize::from(u8::MAX) + 1 {
        return Err(format!(
            "{kind:?}: too many frames ({}, max 256)",
            def.frames.len()
        ));
    }
    if root_def.attach.is_some() {
        return Err(format!("{kind:?}: root frame 0 must have attach = null"));
    }

    let [cx, cy, cz, side] = def.core;
    if side == 0 {
        return Err(format!("{kind:?}: core side must be >= 1"));
    }
    let [rnx, rny, rnz] = root_def.size;
    if usize::from(cx) + usize::from(side) > usize::from(rnx)
        || usize::from(cy) + usize::from(side) > usize::from(rny)
        || usize::from(cz) + usize::from(side) > usize::from(rnz)
    {
        return Err(format!(
            "{kind:?}: core {:?} exceeds root size {:?}",
            def.core, root_def.size
        ));
    }
    if def.split > rny {
        return Err(format!(
            "{kind:?}: split {} exceeds root height {rny}",
            def.split
        ));
    }

    let mut root = build_grid(kind, 0, root_def, def.mm, side)?;
    for dz in 0..usize::from(side) {
        for dy in 0..usize::from(side) {
            for dx in 0..usize::from(side) {
                let (x, y, z) = (
                    usize::from(cx) + dx,
                    usize::from(cy) + dy,
                    usize::from(cz) + dz,
                );
                if !root.vol.get(x, y, z) || root.part_at(x, y, z) != Part::Core {
                    return Err(format!(
                        "{kind:?}: specified core {:?} missing Core cell at ({x}, {y}, {z})",
                        def.core
                    ));
                }
            }
        }
    }
    root.core = (cx, cy, cz);

    match def.fuel {
        Some([fx, fy, fz]) => {
            if fx >= rnx || fy >= rny || fz >= rnz {
                return Err(format!(
                    "{kind:?}: fuel {:?} out of root bounds {:?}",
                    [fx, fy, fz],
                    root_def.size
                ));
            }
            let (x, y, z) = (usize::from(fx), usize::from(fy), usize::from(fz));
            if !root.vol.get(x, y, z) {
                return Err(format!(
                    "{kind:?}: fuel {:?} must reference an occupied root cell",
                    [fx, fy, fz]
                ));
            }
            let part = root.part_at(x, y, z);
            if part != Part::Engine {
                return Err(format!(
                    "{kind:?}: fuel {:?} must reference an Engine cell (found {part:?})",
                    [fx, fy, fz]
                ));
            }
        }
        None if !kind.emplacement() => {
            let has_engine = (0..usize::from(rnz)).any(|z| {
                (0..usize::from(rny)).any(|y| {
                    (0..usize::from(rnx))
                        .any(|x| root.vol.get(x, y, z) && root.part_at(x, y, z) == Part::Engine)
                })
            });
            if !has_engine {
                return Err(format!(
                    "{kind:?}: mobile foundry body requires an Engine cell and fuel anchor"
                ));
            }
            return Err(format!(
                "{kind:?}: mobile foundry body requires a fuel anchor"
            ));
        }
        None => {}
    }

    let mut bufs = CoreBufs::new();
    let status = root.status(&mut bufs);
    if !status.alive {
        return Err(format!("{kind:?}: root core {:?} is not alive", def.core));
    }
    if status.detached > 0 {
        return Err(format!(
            "{kind:?}: root has {} detached cells not connected to core",
            status.detached
        ));
    }
    for (bi, path) in root.weapon_paths().iter().enumerate() {
        if !root.barrel_connected(path, bufs.reached_cols()) {
            return Err(format!(
                "{kind:?}: root barrel {bi} ({:?}..{:?} axis {}) is not continuously occupied",
                path.min, path.max, path.axis
            ));
        }
    }

    for (frame_id, seg_def) in def.frames.iter().enumerate().skip(1) {
        let Some(ref a) = seg_def.attach else {
            return Err(format!(
                "{kind:?}: segment frame {frame_id} requires attach"
            ));
        };
        if usize::from(a.parent) >= frame_id {
            return Err(format!(
                "{kind:?}: segment frame {frame_id} attach.parent {} must be < {frame_id}",
                a.parent
            ));
        }
        let seg_body = build_grid(kind, frame_id, seg_def, def.mm, 1)?;
        for (bi, path) in seg_body.weapon_paths().iter().enumerate() {
            if !seg_body.barrel_connected(path, &seg_body.vol.cols) {
                return Err(format!(
                    "{kind:?}: segment frame {frame_id} barrel {bi} ({:?}..{:?} axis {}) is not continuously occupied",
                    path.min, path.max, path.axis
                ));
            }
        }
        let attach = Attach {
            parent: a.parent,
            pivot: (a.pivot[0], a.pivot[1], a.pivot[2]),
            at: (a.at[0], a.at[1], a.at[2]),
            roll: a.rot[0],
            yaw: a.rot[1],
            pitch: a.rot[2],
            turret: a.turret,
        };
        root.push_segment(attach, seg_body);
    }

    let seg_count = root.segments.len();
    let seg_idx = |li: usize, field: &str, frame_id: u8| -> Result<u8, String> {
        if frame_id == 0 || usize::from(frame_id) > seg_count {
            return Err(format!(
                "{kind:?}: leg {li} {field} frame id {frame_id} out of range 1..={seg_count}"
            ));
        }
        Ok(frame_id - 1)
    };
    for (li, limb) in def.legs.iter().enumerate() {
        let thigh = seg_idx(li, "thigh", limb.thigh)?;
        let shin = seg_idx(li, "shin", limb.shin)?;
        if thigh == shin {
            return Err(format!(
                "{kind:?}: leg {li} thigh and shin must reference distinct frames ({})",
                limb.thigh
            ));
        }
        let knee_ball = limb
            .knee_ball
            .map(|id| seg_idx(li, "knee_ball", id))
            .transpose()?;
        let ankle_ball = limb
            .ankle_ball
            .map(|id| seg_idx(li, "ankle_ball", id))
            .transpose()?;
        let foot = limb.foot.map(|id| seg_idx(li, "foot", id)).transpose()?;
        if limb.support >= 4 {
            return Err(format!(
                "{kind:?}: leg {li} support {} must be < 4",
                limb.support
            ));
        }
        root.push_leg(Leg {
            hip: (limb.hip[0], limb.hip[1], limb.hip[2]),
            knee: (limb.knee[0], limb.knee[1], limb.knee[2]),
            ankle: (limb.ankle[0], limb.ankle[1], limb.ankle[2]),
            thigh,
            shin,
            knee_ball,
            ankle_ball,
            foot,
            support: limb.support,
            phase_shift_pct: limb.phase,
        });
    }

    root.turret_y = def.split;
    root.wheel_radius = def.wheel_radius;
    root.rear_trailer = def.rear_trailer;

    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role_counts(body: &UnitBody) -> [usize; 5] {
        let mut counts = [0usize; 5];
        for z in 0..usize::from(body.vol.nz) {
            for y in 0..usize::from(body.vol.ny) {
                for x in 0..usize::from(body.vol.nx) {
                    if body.vol.get(x, y, z) {
                        counts[body.part_at(x, y, z) as usize] += 1;
                    }
                }
            }
        }
        counts
    }

    fn parse_and_build(kind: RangeUnitKind, json: &str) -> Result<UnitBody, String> {
        let def = modding::foundry::parse(kind, json)?;
        build_body(kind, &def)
    }

    #[test]
    fn unregistered_kinds_return_none_and_do_not_match_kind_of() {
        let foreign = Arc::new(UnitBody::new(4, 4, 4, 1));
        assert_eq!(kind_of(&foreign), None);
        for kind in RangeUnitKind::ALL {
            if !registered(kind) {
                assert!(
                    template(kind).is_none(),
                    "{kind:?}: unregistered kind returned a template"
                );
                assert!(
                    plan(kind).is_none(),
                    "{kind:?}: unregistered kind returned a plan"
                );
                assert!(
                    spawn(kind, [0, 0, 0]).is_none(),
                    "{kind:?}: unregistered kind spawned via foundry"
                );
            }
        }
    }

    fn make_skoba_body(size: [u8; 3], mm: u16, core: (u8, u8, u8), core_size: u8) -> UnitBody {
        let mut body = UnitBody::new_scaled(size[0], size[1], size[2], core_size, mm);
        for dz in 0..usize::from(core_size) {
            for dy in 0..usize::from(core_size) {
                for dx in 0..usize::from(core_size) {
                    body.set(
                        usize::from(core.0) + dx,
                        usize::from(core.1) + dy,
                        usize::from(core.2) + dz,
                        Part::Core,
                    );
                }
            }
        }
        body.core = core;
        body
    }

    #[test]
    fn skoba_variant_validation_checks_mm_size_core_and_segments() {
        let mut base = make_skoba_body([8, 8, 8], 50, (3, 3, 3), 2);
        base.set(5, 3, 3, Part::Armour);

        let mut ok_variant = make_skoba_body([8, 8, 8], 50, (3, 3, 3), 2);
        ok_variant.set(2, 3, 3, Part::Armour);
        assert_eq!(ok_variant.solid_count(), base.solid_count());
        assert!(validate_skoba_variant(&base, &ok_variant, 1).is_ok());

        let lighter_variant = make_skoba_body([8, 8, 8], 50, (3, 3, 3), 2);
        let err = validate_skoba_variant(&base, &lighter_variant, 1).unwrap_err();
        assert!(err.contains("solid count"), "unexpected error: {err}");

        let mut heavier_variant = make_skoba_body([8, 8, 8], 50, (3, 3, 3), 2);
        heavier_variant.set(2, 3, 3, Part::Armour);
        heavier_variant.set(5, 3, 3, Part::Armour);
        let err = validate_skoba_variant(&base, &heavier_variant, 2).unwrap_err();
        assert!(err.contains("solid count"), "unexpected error: {err}");

        let mut wrong_mm = make_skoba_body([8, 8, 8], 40, (3, 3, 3), 2);
        wrong_mm.set(5, 3, 3, Part::Armour);
        assert_eq!(wrong_mm.solid_count(), base.solid_count());
        let err = validate_skoba_variant(&base, &wrong_mm, 1).unwrap_err();
        assert!(err.contains("mm"), "unexpected error: {err}");

        let mut wrong_size = make_skoba_body([10, 8, 8], 50, (3, 3, 3), 2);
        wrong_size.set(5, 3, 3, Part::Armour);
        assert_eq!(wrong_size.solid_count(), base.solid_count());
        let err = validate_skoba_variant(&base, &wrong_size, 1).unwrap_err();
        assert!(err.contains("size"), "unexpected error: {err}");

        let mut wrong_core = make_skoba_body([8, 8, 8], 50, (2, 3, 3), 2);
        wrong_core.set(5, 3, 3, Part::Armour);
        assert_eq!(wrong_core.solid_count(), base.solid_count());
        let err = validate_skoba_variant(&base, &wrong_core, 2).unwrap_err();
        assert!(err.contains("core"), "unexpected error: {err}");

        let mut wrong_core_size = make_skoba_body([8, 8, 8], 50, (3, 3, 3), 1);
        for x in 0..8 {
            wrong_core_size.set(x, 0, 0, Part::Armour);
        }
        assert_eq!(wrong_core_size.solid_count(), base.solid_count());
        let err = validate_skoba_variant(&base, &wrong_core_size, 2).unwrap_err();
        assert!(err.contains("core"), "unexpected error: {err}");

        let attach = Attach {
            parent: 0,
            pivot: (0, 0, 0),
            at: (0, 0, 0),
            roll: 0,
            yaw: 0,
            pitch: 0,
            turret: false,
        };
        let mut segmented_var = make_skoba_body([8, 8, 8], 50, (3, 3, 3), 2);
        segmented_var.set(5, 3, 3, Part::Armour);
        assert_eq!(segmented_var.solid_count(), base.solid_count());
        segmented_var.push_segment(attach, make_skoba_body([2, 2, 2], 50, (0, 0, 0), 1));
        let err = validate_skoba_variant(&base, &segmented_var, 1).unwrap_err();
        assert!(err.contains("segments"), "unexpected error: {err}");

        let mut segmented_base = make_skoba_body([8, 8, 8], 50, (3, 3, 3), 2);
        segmented_base.set(5, 3, 3, Part::Armour);
        assert_eq!(segmented_base.solid_count(), ok_variant.solid_count());
        segmented_base.push_segment(attach, make_skoba_body([2, 2, 2], 50, (0, 0, 0), 1));
        let err = validate_skoba_variant(&segmented_base, &ok_variant, 1).unwrap_err();
        assert!(err.contains("segments"), "unexpected error: {err}");

        assert!(preflight_skoba_variant(&base, 0, "{}").is_err());
        assert!(preflight_skoba_variant(&base, 3, "{}").is_err());
    }

    #[test]
    fn skoba_variants_follow_catalog_registration_and_arc_identity() {
        assert!(skoba_template(3).is_none());
        assert!(skoba_plan(3).is_none());
        assert!(skoba_variant(3).is_none());

        if !registered(RangeUnitKind::SkobaDrone) {
            assert!(raw_skoba_variants().is_none());
            for form in 0..=2 {
                assert!(skoba_template(form).is_none());
                assert!(skoba_plan(form).is_none());
                assert!(skoba_variant(form).is_none());
            }
            return;
        }

        let [compact_raw, cargo_raw] =
            raw_skoba_variants().expect("registered SkobaDrone must expose variant JSON");
        assert!(!compact_raw.is_empty());
        assert!(!cargo_raw.is_empty());

        let t0 = skoba_template(0).expect("SkobaDrone form 0 template");
        let t1 = skoba_template(1).expect("SkobaDrone compact template");
        let t2 = skoba_template(2).expect("SkobaDrone cargo template");
        assert!(Arc::ptr_eq(
            t0,
            template(RangeUnitKind::SkobaDrone).expect("base template")
        ));
        assert!(!Arc::ptr_eq(t0, t1));
        assert!(!Arc::ptr_eq(t0, t2));
        assert!(!Arc::ptr_eq(t1, t2));

        assert_eq!(variant_of(t0), Some((RangeUnitKind::SkobaDrone, 0)));
        assert_eq!(variant_of(t1), Some((RangeUnitKind::SkobaDrone, 1)));
        assert_eq!(variant_of(t2), Some((RangeUnitKind::SkobaDrone, 2)));
        assert_eq!(kind_of(t0), Some(RangeUnitKind::SkobaDrone));
        assert_eq!(kind_of(t1), Some(RangeUnitKind::SkobaDrone));
        assert_eq!(kind_of(t2), Some(RangeUnitKind::SkobaDrone));

        let detached = Arc::new((**t1).clone());
        assert_eq!(variant_of(&detached), None);
        assert_eq!(kind_of(&detached), None);

        assert!(validate_skoba_variant(t0, t1, 1).is_ok());
        assert!(validate_skoba_variant(t0, t2, 2).is_ok());

        let p0 = skoba_plan(0).expect("SkobaDrone form 0 plan");
        let p1 = skoba_plan(1).expect("SkobaDrone compact plan");
        let p2 = skoba_plan(2).expect("SkobaDrone cargo plan");
        assert!(!p0.is_empty() && !p1.is_empty() && !p2.is_empty());
        assert!(!Arc::ptr_eq(&p0[0].1, &p1[0].1));
        assert!(!Arc::ptr_eq(&p0[0].1, &p2[0].1));
        assert!(!Arc::ptr_eq(&p1[0].1, &p2[0].1));

        assert!(preflight_skoba_variant(t0, 1, compact_raw).is_ok());
        assert!(preflight_skoba_variant(t0, 2, cargo_raw).is_ok());
    }

    #[test]
    fn registered_subset_spawns_unlinked_and_linked_with_cached_lookup() {
        for kind in RangeUnitKind::ALL {
            if !registered(kind) {
                continue;
            }

            let unlinked = RangeUnit::of_kind(kind, [0, 0, 0]);
            assert_eq!(unlinked.kind, kind, "{kind:?}: wrong spawned kind");
            assert!(
                unlinked.body.joints.is_none(),
                "{kind:?}: unlinked root should not have joints"
            );
            for (si, seg) in unlinked.body.segments.iter().enumerate() {
                assert!(
                    seg.body.joints.is_none(),
                    "{kind:?}: unlinked segment {si} should not have joints"
                );
            }
            let unlinked_tpl = unlinked
                .authored_template()
                .unwrap_or_else(|| panic!("{kind:?}: unlinked unit missing authored_template"));
            let cached = template(kind)
                .unwrap_or_else(|| panic!("{kind:?}: template(kind) returned None"));
            assert!(
                Arc::ptr_eq(unlinked_tpl, cached),
                "{kind:?}: unlinked authored_template differs from cached template"
            );
            assert_eq!(
                kind_of(unlinked_tpl),
                Some(kind),
                "{kind:?}: kind_of(unlinked authored_template) failed"
            );
            assert_eq!(
                kind_of(cached),
                Some(kind),
                "{kind:?}: kind_of(cached template) failed"
            );
            assert!(
                cached.joints.is_none(),
                "{kind:?}: cached template must remain unjointed"
            );

            let counts = role_counts(&unlinked.body);
            let total: usize = counts.iter().sum();
            let core_cells = usize::from(unlinked.body.core_size).pow(3);
            assert!(total > 0, "{kind:?}: body has zero occupied cells");
            assert!(
                counts[Part::Core as usize] >= core_cells,
                "{kind:?}: core cells {} < required cube {}",
                counts[Part::Core as usize],
                core_cells
            );
            assert!(
                unlinked.status.alive
                    && unlinked.status.attached > 0
                    && unlinked.status.detached == 0,
                "{kind:?}: unlinked status invalid: {:?}",
                unlinked.status
            );
            if !kind.emplacement() {
                let [fx, fy, fz] = unlinked.authored_fuel.unwrap_or_else(|| {
                    panic!("{kind:?}: mobile foundry unit missing authored_fuel")
                });
                let (fx, fy, fz) = (usize::from(fx), usize::from(fy), usize::from(fz));
                assert!(
                    fx < usize::from(unlinked.body.vol.nx)
                        && fy < usize::from(unlinked.body.vol.ny)
                        && fz < usize::from(unlinked.body.vol.nz)
                        && unlinked.body.vol.get(fx, fy, fz)
                        && unlinked.body.part_at(fx, fy, fz) == Part::Engine,
                    "{kind:?}: authored_fuel ({fx}, {fy}, {fz}) must reference an Engine cell"
                );
            } else if let Some([fx, fy, fz]) = unlinked.authored_fuel {
                let (fx, fy, fz) = (usize::from(fx), usize::from(fy), usize::from(fz));
                assert!(
                    fx < usize::from(unlinked.body.vol.nx)
                        && fy < usize::from(unlinked.body.vol.ny)
                        && fz < usize::from(unlinked.body.vol.nz)
                        && unlinked.body.vol.get(fx, fy, fz)
                        && unlinked.body.part_at(fx, fy, fz) == Part::Engine,
                    "{kind:?}: emplacement authored_fuel ({fx}, {fy}, {fz}) must reference an Engine cell"
                );
            }

            let mut linked = RangeUnit::of_kind(kind, [0, 0, 0]);
            linked.link_stock();
            let linked_tpl = linked
                .authored_template()
                .unwrap_or_else(|| panic!("{kind:?}: linked unit missing authored_template"));
            assert!(
                Arc::ptr_eq(linked_tpl, cached),
                "{kind:?}: linked authored_template differs from cached template"
            );
            assert_eq!(
                kind_of(linked_tpl),
                Some(kind),
                "{kind:?}: kind_of(linked authored_template) failed"
            );

            let cached_plan =
                plan(kind).unwrap_or_else(|| panic!("{kind:?}: plan(kind) returned None"));
            assert!(
                !cached_plan.is_empty(),
                "{kind:?}: cached plan must not be empty"
            );
            assert!(
                linked.body.joints.is_some(),
                "{kind:?}: linked root missing joints"
            );
            for &(frame, ref expected) in cached_plan {
                let bound = if frame == 0 {
                    linked.body.joints.as_ref()
                } else {
                    linked.body.segments[frame - 1].body.joints.as_ref()
                };
                let bound = bound.unwrap_or_else(|| {
                    panic!("{kind:?}: linked frame {frame} missing bound joints")
                });
                assert!(
                    Arc::ptr_eq(bound, expected),
                    "{kind:?}: linked frame {frame} joints do not share cached Arc"
                );
            }
            for (si, seg) in linked.body.segments.iter().enumerate() {
                assert!(
                    seg.body.joints.is_some(),
                    "{kind:?}: linked segment {si} missing joints"
                );
            }
            let has_ligaments = cached_plan
                .iter()
                .any(|(_, j)| j.has_seams() || !j.mount().is_empty() || !j.drive().is_empty());
            assert!(
                has_ligaments,
                "{kind:?}: linked plan has no seams, mount sockets or drive ligaments"
            );
            if !linked.body.segments.is_empty() {
                assert!(
                    cached_plan
                        .iter()
                        .any(|&(f, ref j)| f > 0 && !j.mount().is_empty()),
                    "{kind:?}: segmented unit has no segment mount ligaments"
                );
            }

            let mut bufs = CoreBufs::new();
            let linked_status = linked.body.status(&mut bufs);
            assert!(
                linked_status.alive && linked_status.attached > 0 && linked_status.detached == 0,
                "{kind:?}: linked status invalid: {:?}",
                linked_status
            );
            assert!(
                cached.joints.is_none(),
                "{kind:?}: linking mutated cached template"
            );
        }
    }

    #[test]
    fn multi_leg_catalog_phases_form_diagonal_cohorts() {
        let offsets = [25, 75, 0, 50];
        for (kind, pairs) in [
            (
                RangeUnitKind::Spider,
                &[(1, 6), (0, 7), (3, 4), (2, 5)][..],
            ),
            (RangeUnitKind::Iris, &[(0, 3), (1, 2)][..]),
        ] {
            let body = template(kind).expect("registered Foundry body");
            let (cx, cz) = (
                i16::from(body.vol.nx) / 2,
                i16::from(body.vol.nz) / 2,
            );
            for &(a, b) in pairs {
                let (a, b) = (body.legs[a], body.legs[b]);
                assert!(
                    (a.hip.0 - cx) * (b.hip.0 - cx) < 0
                        && (a.hip.2 - cz) * (b.hip.2 - cz) < 0,
                    "{kind:?}"
                );
                let phase = |leg: voxel::unit::Leg| {
                    (offsets[usize::from(leg.support)] + i32::from(leg.phase_shift_pct)) % 100
                };
                assert_eq!(phase(a), phase(b), "{kind:?} diagonal phase mismatch");
            }
        }
        let iris = template(RangeUnitKind::Iris).expect("Iris body");
        let phases: Vec<_> = iris
            .legs
            .iter()
            .map(|leg| (offsets[usize::from(leg.support)] + i32::from(leg.phase_shift_pct)) % 100)
            .collect();
        assert_eq!(phases, [0, 75, 75, 0]);
    }

    #[test]
    fn build_body_maps_roles_legs_turret_and_rejects_invalid_specs() {
        let valid_json = r#"{
            "kind": "Spider",
            "mm": 100,
            "core": [0, 0, 0, 1],
            "split": 0,
            "fuel": [1, 0, 0],
            "wheel_radius": 3,
            "rear_trailer": false,
            "frames": [
                {
                    "size": [2, 2, 2],
                    "cells": "5263112435111124",
                    "owners": "0000000000000000",
                    "names": ["hull"],
                    "pins": [],
                    "retention": [],
                    "drive": [],
                    "release": false,
                    "barrels": [[[1, 1, 0], [2, 2, 2], 2]],
                    "attach": null
                },
                {
                    "size": [1, 1, 1],
                    "cells": "11",
                    "owners": "00",
                    "names": ["thigh"],
                    "pins": [],
                    "retention": [],
                    "drive": [],
                    "release": false,
                    "barrels": [],
                    "attach": {
                        "at": [2, 0, 0],
                        "pivot": [0, 0, 0],
                        "parent": 0,
                        "rot": [10, 20, 30],
                        "turret": false,
                        "carrier": 0,
                        "pads": 1,
                        "faces": 1,
                        "hold": null
                    }
                },
                {
                    "size": [1, 1, 1],
                    "cells": "11",
                    "owners": "00",
                    "names": ["shin"],
                    "pins": [],
                    "retention": [],
                    "drive": [],
                    "release": false,
                    "barrels": [],
                    "attach": {
                        "at": [1, 0, 0],
                        "pivot": [0, 0, 0],
                        "parent": 1,
                        "rot": [0, 0, 0],
                        "turret": true,
                        "carrier": 0,
                        "pads": 1,
                        "faces": 1,
                        "hold": 4
                    }
                }
            ],
            "legs": [
                {
                    "hip": [2, 0, 0],
                    "knee": [3, 0, 0],
                    "ankle": [4, 0, 0],
                    "thigh": 1,
                    "shin": 2,
                    "foot": null,
                    "support": 0,
                    "knee_ball": null,
                    "ankle_ball": null,
                    "phase": 25
                }
            ]
        }"#;

        let body = parse_and_build(RangeUnitKind::Spider, valid_json)
            .expect("valid foundry body should build");
        assert_eq!(body.mm, 100);
        assert_eq!(body.core, (0, 0, 0));
        assert_eq!(body.core_size, 1);
        assert_eq!(body.turret_y, 0);
        assert_eq!(body.wheel_radius, 3);
        assert!(!body.rear_trailer);

        let trailer_json = valid_json
            .replace("\"wheel_radius\": 3", "\"wheel_radius\": 0")
            .replace("\"rear_trailer\": false", "\"rear_trailer\": true");
        let trailer_body =
            parse_and_build(RangeUnitKind::Spider, &trailer_json).expect("trailer body");
        assert_eq!(trailer_body.wheel_radius, 0);
        assert!(trailer_body.rear_trailer);

        let wheeled_trailer =
            valid_json.replace("\"rear_trailer\": false", "\"rear_trailer\": true");
        assert!(parse_and_build(RangeUnitKind::Spider, &wheeled_trailer).is_err());
        assert_eq!(body.part_at(0, 0, 0), Part::Core);
        assert_eq!(body.finish_at(0, 0, 0), 5);
        assert_eq!(body.part_at(1, 0, 0), Part::Engine);
        assert_eq!(body.part_at(0, 1, 0), Part::Armour);
        assert_eq!(body.part_at(1, 1, 0), Part::Weapon);
        assert_eq!(body.part_at(0, 0, 1), Part::Sensor);
        assert_eq!(body.segments.len(), 2);
        assert!(body.segments.iter().any(|s| s.attach.turret));
        assert_eq!(body.segments[0].attach.roll, 10);
        assert_eq!(body.segments[0].attach.yaw, 20);
        assert_eq!(body.segments[0].attach.pitch, 30);
        assert_eq!(body.legs.len(), 1);
        assert_eq!(body.legs[0].thigh, 0);
        assert_eq!(body.legs[0].shin, 1);
        assert_eq!(body.legs[0].phase_shift_pct, 25);

        let no_turret = valid_json.replace("\"turret\": true", "\"turret\": false");
        let static_body =
            parse_and_build(RangeUnitKind::Spider, &no_turret).expect("no-turret body");
        assert_eq!(static_body.turret_y, 0);
        assert!(static_body.segments.iter().all(|s| !s.attach.turret));

        let explicit_split = no_turret.replace("\"split\": 0", "\"split\": 1");
        let split_body =
            parse_and_build(RangeUnitKind::Spider, &explicit_split).expect("split body");
        assert_eq!(split_body.turret_y, 1);

        let missing_true_core = valid_json.replace("\"core\": [0, 0, 0, 1]", "\"core\": [1, 0, 0, 1]");
        assert!(parse_and_build(RangeUnitKind::Spider, &missing_true_core).is_err());

        let zero_mm = valid_json.replace("\"mm\": 100", "\"mm\": 0");
        assert!(parse_and_build(RangeUnitKind::Spider, &zero_mm).is_err());

        let bad_role = valid_json.replace("\"5263112435111124\"", "\"5266112435111124\"");
        assert!(parse_and_build(RangeUnitKind::Spider, &bad_role).is_err());

        let bad_owners = valid_json.replace("\"0000000000000000\"", "\"0000\"");
        assert!(parse_and_build(RangeUnitKind::Spider, &bad_owners).is_err());

        let bad_parent = valid_json.replace("\"parent\": 1", "\"parent\": 2");
        assert!(parse_and_build(RangeUnitKind::Spider, &bad_parent).is_err());

        let root_leg_id = valid_json.replace("\"thigh\": 1", "\"thigh\": 0");
        assert!(parse_and_build(RangeUnitKind::Spider, &root_leg_id).is_err());

        let bad_support = valid_json.replace("\"support\": 0", "\"support\": 4");
        assert!(parse_and_build(RangeUnitKind::Spider, &bad_support).is_err());

        let bad_split = valid_json.replace("\"split\": 0", "\"split\": 3");
        assert!(parse_and_build(RangeUnitKind::Spider, &bad_split).is_err());
    }

    #[test]
    fn load_validates_fuel_and_engine_before_spawn() {
        let base_json = r#"{
            "kind": "Spider",
            "mm": 100,
            "core": [0, 0, 0, 1],
            "split": 0,
            "fuel": [1, 0, 0],
            "wheel_radius": 0,
            "rear_trailer": false,
            "frames": [
                {
                    "size": [2, 2, 2],
                    "cells": "5263112435111124",
                    "owners": "0000000000000000",
                    "names": ["hull"],
                    "pins": [],
                    "retention": [],
                    "drive": [],
                    "release": false,
                    "barrels": [],
                    "attach": null
                }
            ],
            "legs": []
        }"#;

        let loaded = load(RangeUnitKind::Spider, base_json)
            .expect("mobile unit with engine fuel anchor should load");
        assert_eq!(loaded.fuel, Some([1, 0, 0]));
        assert_eq!(loaded.template.part_at(1, 0, 0), Part::Engine);

        // Generic modding parser stays permissive; sim-core foundry::load enforces fuel rules.
        let missing_fuel = base_json.replace("\"fuel\": [1, 0, 0]", "\"fuel\": null");
        assert!(modding::foundry::parse(RangeUnitKind::Spider, &missing_fuel).is_ok());
        let err = load(RangeUnitKind::Spider, &missing_fuel)
            .err()
            .expect("mobile unit with missing fuel should fail");
        assert!(err.contains("requires a fuel anchor"), "{err}");

        let no_engine = missing_fuel.replace("5263112435111124", "5211112435111124");
        assert!(modding::foundry::parse(RangeUnitKind::Spider, &no_engine).is_ok());
        let err = load(RangeUnitKind::Spider, &no_engine)
            .err()
            .expect("mobile unit without engine should fail");
        assert!(err.contains("requires an Engine cell"), "{err}");

        let wrong_role_armour = base_json.replace("\"fuel\": [1, 0, 0]", "\"fuel\": [0, 1, 0]");
        let err = load(RangeUnitKind::Spider, &wrong_role_armour)
            .err()
            .expect("armour fuel anchor should fail");
        assert!(err.contains("Engine cell"), "{err}");

        let wrong_role_core = base_json.replace("\"fuel\": [1, 0, 0]", "\"fuel\": [0, 0, 0]");
        let err = load(RangeUnitKind::Spider, &wrong_role_core)
            .err()
            .expect("core fuel anchor should fail");
        assert!(err.contains("Engine cell"), "{err}");

        let empty_fuel_cell = base_json
            .replace("5263112435111124", "5200112435111124")
            .replace("0000000000000000", "00000000000000");
        let err = load(RangeUnitKind::Spider, &empty_fuel_cell)
            .err()
            .expect("empty fuel anchor should fail");
        assert!(err.contains("occupied root cell"), "{err}");

        let oob_fuel = base_json.replace("\"fuel\": [1, 0, 0]", "\"fuel\": [2, 0, 0]");
        let err = load(RangeUnitKind::Spider, &oob_fuel)
            .err()
            .expect("out-of-bounds fuel anchor should fail");
        assert!(err.contains("out of root bounds"), "{err}");

        // Fixed emplacements may omit fuel and engine; explicit fuel still must be Engine.
        let emplacement_no_fuel =
            no_engine.replace("\"kind\": \"Spider\"", "\"kind\": \"TurretT1\"");
        let turret = load(RangeUnitKind::TurretT1, &emplacement_no_fuel)
            .expect("emplacement without engine or fuel should load");
        assert_eq!(turret.fuel, None);

        let emplacement_engine_fuel =
            base_json.replace("\"kind\": \"Spider\"", "\"kind\": \"TurretT1\"");
        let turret_with_fuel = load(RangeUnitKind::TurretT1, &emplacement_engine_fuel)
            .expect("emplacement with explicit engine fuel should load");
        assert_eq!(turret_with_fuel.fuel, Some([1, 0, 0]));

        let emplacement_wrong_role =
            wrong_role_armour.replace("\"kind\": \"Spider\"", "\"kind\": \"TurretT1\"");
        let err = load(RangeUnitKind::TurretT1, &emplacement_wrong_role)
            .err()
            .expect("emplacement wrong-role fuel should fail");
        assert!(err.contains("Engine cell"), "{err}");
    }
}
