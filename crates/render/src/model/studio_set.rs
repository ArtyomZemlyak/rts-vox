//! Explicit Studio body packs. Immutable bindings share the ordinary model
//! catalog, atlas, damage and debris paths. No scene field is a filename.
use super::{catalog, Pack, MODELS};
use modding::range::RangeUnitKind::{self, Base, Tank};
use std::{path::PathBuf, sync::Arc};
use voxel::unit::UnitBody;

// Append-only slots. The first 12 ids are reserved for the legacy search
// path and --studio. Rolling stock and Foundry occupy 159 and above.
const FIRST: u8 = 128;
const VARIANTS: &[(&str, &str, RangeUnitKind)] = &[
    ("ranger", "default", Tank),
    ("ranger", "energy", Tank),
    ("ranger", "kinetic", Tank),
    ("scout", "default", Tank),
    ("scout", "mast", Tank),
    ("bastion", "default", Base),
    ("bastion", "uplink", Base),
    ("stack", "default", Base),
    ("stack", "shield", Base),
];
const END: u8 = FIRST + 2 * VARIANTS.len() as u8;
const _: () = assert!(END <= super::series::rolling::ATLAS);
pub const MAX_FILE_BYTES: usize = super::MAX_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    index: u8,
    pub id: &'static str,
    pub variant: &'static str,
    pub scale: u16,
    pub kind: RangeUnitKind,
}

impl Slot {
    pub fn index(self) -> u8 { self.index }

    /// Local Y, independent of placement, physical pitch and weapon finish.
    /// Zero preserves the original rigid layouts when paired with rigid packs.
    pub fn accepts_split(self, split: u8) -> bool {
        split == 0 || matches!((self.id, split), ("ranger", 12) | ("scout", 10))
    }
}

pub(super) fn slot(index: u8) -> Option<Slot> {
    let n = index.checked_sub(FIRST)?;
    let &(id, variant, kind) = VARIANTS.get(usize::from(n / 2))?;
    Some(Slot { index, id, variant, kind, scale: 1 + u16::from(n % 2) })
}

pub fn slots() -> impl Iterator<Item = Slot> {
    (FIRST..END).filter_map(slot)
}

pub fn installed() -> impl Iterator<Item = Slot> {
    MODELS.get().into_iter().flatten().filter_map(|p| slot(p.index))
}

pub fn bound(template: &Arc<UnitBody>, kind: RangeUnitKind) -> Option<&'static Pack> {
    if !matches!(kind, Tank | Base) || slot(MODELS.get()?.first()?.index).is_none() {
        return None;
    }
    super::cached_binding(template, Some(kind))
}

/// A candidate owns the parsed bytes until the entire batch is validated.
pub struct Candidate {
    #[cfg(feature = "foundry")]
    path: PathBuf,
    pack: Pack,
}

impl Candidate {
    pub fn parse(entry: Slot, path: PathBuf, bytes: Box<[u8]>) -> Result<Self, &'static str> {
        if slot(entry.index) != Some(entry)
            || !bytes.starts_with(b"VXM2\x03\x01")
            || bytes.get(9) != Some(&1) || !entry.accepts_split(bytes[8])
        {
            return Err("expected one VXM2 v3 frame with the Studio bearing and emissive map");
        }
        let mut pack = Pack::parse(bytes).ok_or("invalid VXM2 geometry, texture or grid")?;
        if pack.mm != 100 * entry.scale {
            return Err("wrong physical pitch");
        }
        let pbr = pack.pbr.as_ref().ok_or("missing PBR data")?;
        // The VXM2 parser has already checked all KTX2 formats, mip levels,
        // QOI stream, owner CSR, local triangle bounds and finite tangents.
        if pbr.textures.albedo.get(20..24) != Some(&2048u32.to_le_bytes()[..]) {
            return Err("expected a 2048px Studio atlas");
        }
        let group = pbr.groups.first().ok_or("missing sliced mesh")?;
        let intact = group.intact.as_ref().ok_or("missing intact mesh")?;
        if intact.tris.is_empty() || group.tris.is_empty()
            || intact.tris.iter().any(|t| t.flags > 1)
            || group.tris.iter().any(|t| t.flags > 1)
        {
            return Err("both opaque shell meshes are required");
        }
        if pack.turret_y != 0 {
            for layer in [0, 1] {
                if !intact.tris.iter().any(|t| t.layer == layer)
                    || !group.tris.iter().any(|t| t.layer == layer)
                {
                    return Err("missing hull or turret layer in Studio mesh");
                }
            }
        }
        pack.index = entry.index;
        #[cfg(not(feature = "foundry"))]
        let _ = path;
        Ok(Self {
            #[cfg(feature = "foundry")]
            path,
            pack,
        })
    }

    pub fn matches(&self, template: &UnitBody) -> bool {
        self.pack.matches(template)
    }

    pub fn index(&self) -> u8 { self.pack.index }
}

/// Startup only. Never stage textures or mutate the catalog while validating
/// a partial batch. Like preload_pack, completes before any PBR worker starts.
pub fn install(batch: Vec<Candidate>) -> Result<(), &'static str> {
    const LATE: &str = "Studio packs must be selected before model lookup";
    if MODELS.get().is_some() { return Err(LATE); }
    if batch.is_empty() { return Err("empty Studio batch"); }
    let mut models = catalog();
    let mut used = [false; 256];
    for model in &models { used[usize::from(model.index)] = true; }
    for entry in &batch {
        if std::mem::replace(&mut used[usize::from(entry.index())], true) {
            return Err("duplicate Studio catalog index");
        }
    }
    #[cfg(feature = "foundry")]
    let mut staged = Vec::with_capacity(batch.len());
    let mut imports = Vec::with_capacity(batch.len() + models.len());
    for entry in batch {
        #[cfg(feature = "foundry")]
        let mut entry = entry;
        #[cfg(feature = "foundry")]
        {
            let id = entry.index();
            let blobs = entry.pack.pbr.as_mut()
                .and_then(|p| p.textures.take_ktx2_blobs())
                .ok_or("missing Studio PBR payload")?;
            staged.push((id, entry.path, blobs));
        }
        imports.push(entry.pack);
    }
    imports.append(&mut models);
    MODELS.set(imports).map_err(|_| LATE)?;
    #[cfg(feature = "foundry")]
    for (id, path, blobs) in staged {
        super::foundry::register_preloaded_pbr_pack(id, &path, Some(blobs));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_are_unique_stable_and_separate_from_stock() {
        let all: Vec<_> = slots().collect();
        assert_eq!(all.len(), 18);
        for (i, s) in all.iter().enumerate() {
            assert_eq!(slot(s.index()), Some(*s));
            assert_eq!(s.scale, 1 + (i % 2) as u16);
            assert_eq!(s.kind, if i < 10 { Tank } else { Base });
            assert!(all[..i].iter().all(|other| other.index != s.index
                && (other.id, other.variant, other.scale) != (s.id, s.variant, s.scale)));
        }
        for legacy in [0, 11, 127, 159, 160, 224] {
            assert!(slot(legacy).is_none());
        }
    }

    #[test]
    fn only_armed_models_admit_their_own_bearing_or_legacy_rigid_layout() {
        for s in slots() {
            assert!(s.accepts_split(0));
            let expected = match s.id {
                "ranger" => Some(12),
                "scout" => Some(10),
                _ => None,
            };
            for y in 1..=u8::MAX {
                assert_eq!(s.accepts_split(y), Some(y) == expected);
            }
        }
    }

    #[test]
    fn malformed_candidates_do_not_install() {
        let mut s = slots().next().unwrap();
        for raw in [&b""[..], b"VXP2", b"VXM2\x03\x01\x64\x00\x00\x01"] {
            assert!(Candidate::parse(s, PathBuf::new(), raw.into()).is_err());
        }
        s.scale = u16::MAX;
        assert!(Candidate::parse(s, PathBuf::new(), b"VXM2"[..].into()).is_err());
    }
}
