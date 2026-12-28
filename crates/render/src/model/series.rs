//! Registered outer assemblies for the original playable roster.
//!
//! The physical game templates retain all their roles, cavities, segmentation
//! and resource costs. The additional continuous surfaces use the same clipped
//! solids as VXP. Only cells with a painted part are indexed. A power plant
//! with a million occupied cells needs no second copy of its collision grid.
use super::{Cell, MeshBuf, Pack, Reader, Rigid, UnitBody, View, MAX_BYTES, OUTSIDE};
use crate::look;
use modding::range::RangeUnitKind;
use std::sync::OnceLock;

#[path = "series/hardware.rs"]
mod hardware;
#[path = "series/rail.rs"]
mod rail;
#[path = "series/rolling.rs"]
pub mod rolling;

pub(crate) use hardware::seat_rail_treads;
/// Top of the rendered rail above the simulation path, in world dm.
pub const RAIL_HEAD_Y: f32 = 2.;

const HULL: u8 = 254;
const UPPER: u8 = 255;
const PAD: u8 = 4;
const Q: u16 = 64;

struct Assembly {
    segment: u8,
    size: Cell,
    mm: u16,
    pack: Pack,
}

#[cfg(feature = "foundry")]
fn fleet_data(_kind: RangeUnitKind) -> &'static [u8] {
    // Foundry replaces the original Classic fleet, but the variable-width
    // rolling stock keeps its procedural bodies in both builds.
    &[]
}

#[cfg(not(feature = "foundry"))]
fn fleet_data(kind: RangeUnitKind) -> &'static [u8] {
    macro_rules! assets {
        ($($tag:ident),* $(,)?) => {
            match kind {
                $(RangeUnitKind::$tag => include_bytes!(concat!(
                    "../../../../data/asset-studio/fleet/series/", stringify!($tag), ".vxf"
                )).as_slice(),)*
                RangeUnitKind::EclipseT1 | RangeUnitKind::AegisVortexT1
                | RangeUnitKind::BehemothT3 | RangeUnitKind::NimbusT4 => data(kind.classic_rig()),
                RangeUnitKind::Meridian
                | RangeUnitKind::Iris
                | RangeUnitKind::Fumarole
                | RangeUnitKind::RailLoco
                | RangeUnitKind::RailWagon
                | RangeUnitKind::RailDeck
                | RangeUnitKind::RailBorer
                | RangeUnitKind::RailLoader
                | RangeUnitKind::RailDepot
                | RangeUnitKind::RailFieldFactory => &[],
            }
        };
    }
    assets!(
        Tank,
        LightningTank,
        EidolonTank,
        Artillery,
        ArtilleryT2,
        Strider,
        Spider,
        Walker04,
        Commander,
        RazlomT3,
        TurretT1,
        TurretT2,
        ArtilleryTurretT2,
        ArtilleryTurretT3,
        NuclearSilo,
        Base,
        KilFactoryT1,
        KilFactoryT2,
        KilFactoryT3,
        KilFactoryT4,
        GrebenStorage,
        PowerPlantT1,
        PowerPlantT2,
        PowerPlantT3,
        PryahaT4,
        KupelT4,
        Crawler,
        SkobaDrone,
    )
}

fn data(kind: RangeUnitKind) -> &'static [u8] {
    rail::asset(kind).unwrap_or_else(|| fleet_data(kind))
}

/// Coarse-to-fine coordinates on a signed, 1/256-cell subgrid. Padding
/// affects vertex storage only, never the owner's physical cell address.
fn layer(bytes: &[u8], size: Cell, mm: u16) -> Option<Pack> {
    let mut r = Reader { data: bytes, at: 0 };
    if r.take(4)? != b"VXA1" {
        return None;
    }
    let expanded: Cell = r.take(3)?.try_into().ok()?;
    for (n, v) in size.into_iter().zip(expanded) {
        if n == 0 || n.checked_add(2 * PAD)? != v {
            return None;
        }
    }
    if r.byte()? != 1 || r.short()? != Q {
        return None;
    }
    let count = r.short()?;
    if count == 0 || count == OUTSIDE {
        return None;
    }
    let [nx, ny, nz] = expanded.map(usize::from);
    let mut cells = Vec::with_capacity(count as usize);
    let mut lookup = Vec::with_capacity(count as usize);
    let mut next = 0;
    for id in 0..count {
        let i = r.number()?;
        if i < next || i >= nx * ny * nz || r.byte()? != 17 {
            return None;
        }
        next = i + 1;
        let mut p = [(i % nx) as u8, (i / nx % ny) as u8, (i / nx / ny) as u8];
        for a in 0..3 {
            p[a] = p[a].checked_sub(PAD)?;
            if p[a] >= size[a] {
                return None;
            }
        }
        cells.push((p, 17));
        lookup.push((p, id));
    }
    lookup.sort_unstable();
    let n = r.number()?;
    if n == 0 || n > u16::MAX as usize {
        return None;
    }
    let mut solids = Vec::new();
    let mut incident = Vec::new();
    for index in 0..n {
        let solid = r.solid(expanded, [PAD; 3], Q, count, false)?;
        incident.extend(solid.portions.iter().map(|p| (p.owner, index as u16)));
        solids.push(solid);
    }
    if r.take(4)? != b"\x01S\x01S" || r.at != bytes.len() {
        return None;
    }
    incident.sort_unstable();
    let group = Rigid {
        origin: [0; 3],
        frame_cells: [cells.len(), 0],
        neighbours: Vec::new(),
        cells,
        lookup,
        incident,
        solids,
    };
    Some(Pack {
        index: 0,
        turret_y: 0,
        paint: None,
        team_paint: [0; look::FINISHES],
        size,
        mm,
        title: "".into(),
        callsign: "".into(),
        groups: vec![group],
        data: bytes.into(),
        pbr: None,
    })
}

fn decode(bytes: &[u8]) -> Option<Vec<Assembly>> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let mut r = Reader { data: bytes, at: 0 };
    if r.take(4)? != b"VXF1" {
        return None;
    }
    let mut groups = Vec::<Assembly>::new();
    let n = r.byte()?;
    if n == 0 {
        return None;
    }
    for _ in 0..n {
        let segment = r.byte()?;
        if groups.iter().any(|g| g.segment == segment) {
            return None;
        }
        let size = r.take(3)?.try_into().ok()?;
        let mm = r.short()?;
        if mm == 0 {
            return None;
        }
        let len = r.number()?;
        let pack = layer(r.take(len)?, size, mm)?;
        groups.push(Assembly {
            segment,
            size,
            mm,
            pack,
        });
    }
    (r.at == bytes.len()).then_some(groups)
}

fn assemblies(kind: RangeUnitKind) -> &'static [Assembly] {
    static SERIES: [OnceLock<Vec<Assembly>>; RangeUnitKind::COUNT] =
        [const { OnceLock::new() }; RangeUnitKind::COUNT];
    SERIES[kind.index()].get_or_init(|| decode(data(kind)).unwrap_or_default())
}

pub fn available(kind: RangeUnitKind) -> bool {
    !data(kind).is_empty()
}

/// Segment 255 is the caster's virtual cutter. It shares the main chassis
/// coordinates, with complementary occupancy masks on the two calls.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    kind: RangeUnitKind,
    body: &UnitBody,
    segment: Option<usize>,
    upper: bool,
    pivot: [f32; 3],
    tint: [f32; 3],
    buffers: &mut [MeshBuf; look::FINISHES],
    present: impl Fn(Cell) -> bool,
    dent: impl Fn(Cell) -> f32,
    selected: Option<&[Cell]>,
) {
    if rail::asset(kind).is_some() {
        if segment.is_none() && !upper {
            rail::draw(kind, body, pivot, tint, buffers, present, dent, selected);
        }
        return;
    }
    let tag = match segment {
        Some(255) => HULL,
        Some(i) => i as u8,
        None if upper && body.turret_y > 0 => UPPER,
        None => HULL,
    };
    let size = [body.vol.nx, body.vol.ny, body.vol.nz];
    if let Some(part) = assemblies(kind)
        .iter()
        .find(|p| p.segment == tag && p.size == size && p.mm == body.mm)
    {
        part.pack.draw_selected(
            None,
            pivot,
            tint,
            buffers,
            present,
            dent,
            View::Mesh,
            selected,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::blast::RangeUnit;

    #[test]
    fn fleet_mounts_match_exact_occupied_cells_on_the_correct_rigid_body() {
        for kind in RangeUnitKind::ALL {
            let native_foundry = {
                #[cfg(feature = "foundry")]
                {
                    sim_core::blast::foundry::registered(kind)
                }
                #[cfg(not(feature = "foundry"))]
                {
                    false
                }
            };
            if kind.studio_chassis() || native_foundry {
                if kind.studio_chassis() {
                    assert!(!available(kind));
                }
                let u = RangeUnit::of_kind(kind, [0; 3]);
                let source = u.authored_template().expect("native GLB missing template");
                let pack = super::super::bound(source).expect("native GLB missing binding");
                assert!(pack.matches(&u.body));
                continue;
            }
            if kind.is_rail() && rail::asset(kind).is_none() {
                // Rail buildings have no VXF. Check the four moving bodies below
                // as well as their variable-width variants in rail::tests.
                let u = RangeUnit::of_kind(kind, [0; 3]);
                assert!(
                    u.body.solid_count() > 0,
                    "{kind:?} procedural template is empty"
                );
                continue;
            }
            let unit = RangeUnit::of_kind(kind, [0; 3]);
            let rows = assemblies(kind);
            assert!(!rows.is_empty(), "{kind:?} has no registered assembly");
            for row in rows {
                let body = match row.segment {
                    HULL | UPPER => &unit.body,
                    i => &unit.body.segments[usize::from(i)].body,
                };
                assert_eq!(row.mm, body.mm);
                assert_eq!(row.size, [body.vol.nx, body.vol.ny, body.vol.nz]);
                let rigid = &row.pack.groups[0];
                assert!(!rigid.cells.is_empty());
                let mut references = vec![0; rigid.cells.len()];
                for &(id, _) in &rigid.incident {
                    references[usize::from(id)] += 1;
                }
                for (&([x, y, z], _), n) in rigid.cells.iter().zip(references) {
                    assert!(n > 0, "{kind:?} unused mount");
                    assert!(
                        body.vol.get(x.into(), y.into(), z.into()),
                        "{kind:?} floating mount"
                    );
                    if matches!(row.segment, HULL | UPPER) {
                        assert_eq!(
                            body.turret_y > 0 && y >= body.turret_y,
                            row.segment == UPPER
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn whole_split_and_detached_equipment_use_the_same_geometry() {
        for kind in RangeUnitKind::ALL {
            for row in assemblies(kind) {
                let rigid = &row.pack.groups[0];
                let sample = rigid.cells[rigid.cells.len() / 2].0;
                let draw_cells = |keep: &dyn Fn(Cell) -> bool, selected: Option<&[Cell]>| {
                    let mut bufs = std::array::from_fn(|_| MeshBuf::default());
                    row.pack.draw_selected(
                        None,
                        [0.; 3],
                        [0.2; 3],
                        &mut bufs,
                        keep,
                        |p| if p == sample { 0.25 } else { 0. },
                        View::Mesh,
                        selected,
                    );
                    for b in &bufs {
                        assert_eq!(b.nrm.len(), b.pos.len());
                        assert!(b.idx.iter().all(|i| (*i as usize) < b.pos.len()));
                        assert!(
                            b.nrm
                                .iter()
                                .all(|&n| bevy::prelude::Vec3::from(n).is_normalized()),
                            "{kind:?}"
                        );
                        assert!(b.pos.iter().flatten().all(|v| v.is_finite()));
                    }
                    bufs
                };
                let none = draw_cells(&|_| false, None);
                assert!(none.iter().all(|b| b.pos.is_empty() && b.idx.is_empty()));
                let intact = draw_cells(&|_| true, None);
                assert!(intact.iter().any(|b| !b.idx.is_empty()));
                let part = draw_cells(&|p| p == sample, None);
                let sparse = draw_cells(&|p| p == sample, Some(&[sample]));
                assert!(
                    sparse.iter().any(|b| !b.idx.is_empty()),
                    "{kind:?} empty mount {sample:?}"
                );
                for (a, b) in part.iter().zip(sparse.iter()) {
                    assert_eq!(a.idx, b.idx);
                    assert_eq!(a.pos, b.pos);
                }
            }
        }
    }

    #[test]
    fn malformed_equipment_is_not_accepted_as_a_partial_model() {
        #[cfg(feature = "foundry")]
        let owned = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/asset-studio/fleet/series/Tank.vxf"
        ))
        .expect("read Tank.vxf from disk");
        #[cfg(feature = "foundry")]
        let bytes: &[u8] = &owned;
        #[cfg(not(feature = "foundry"))]
        let bytes: &[u8] = data(RangeUnitKind::Tank);

        assert!(decode(bytes).is_some(), "valid Tank.vxf must decode");
        for n in [0, 1, 4, 5, 7, 25, bytes.len() / 2, bytes.len() - 1] {
            assert!(decode(&bytes[..n]).is_none());
        }
        let mut bad = bytes.to_vec();
        bad.push(0);
        assert!(decode(&bad).is_none());
        bad.pop();
        bad[6] = 0;
        assert!(decode(&bad).is_none());
    }
}
