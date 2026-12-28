//! Voxel Studio equipment on the procedural, damageable rolling stock.
//! The fixed train grid lives in voxel, also under Foundry. VXF contains
//! the continuous surfaces and their cell slices for debris and live damage.
use super::{assemblies, hardware, look, Cell, MeshBuf, Pack, RangeUnitKind, UnitBody, View, HULL};
use std::sync::OnceLock;

pub(super) fn asset(kind: RangeUnitKind) -> Option<&'static [u8]> {
    macro_rules! train {
        ($($tag:ident),*) => {
            match kind {
                $(RangeUnitKind::$tag => Some(include_bytes!(concat!(
                    "../../../../../data/asset-studio/rail/", stringify!($tag), ".vxf"
                )).as_slice()),)*
                _ => None,
            }
        };
    }
    train!(RailLoco, RailBorer, RailDeck, RailWagon)
}

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub(super) scale: u8,
    pub(super) lanes: u8,
    pub(super) slots: u8,
    template: Cell,
}

impl Layout {
    pub(super) fn new(kind: RangeUnitKind, body: &UnitBody) -> Option<Self> {
        use RangeUnitKind::*;
        let scale = match body.mm {
            100 => 1u8,
            200 => 2,
            _ => return None,
        };
        let [length, height, width] =
            [body.vol.nx, body.vol.ny, body.vol.nz].map(|n| u16::from(n) * u16::from(scale));
        let lanes = ((width + 4) / 40) as u8;
        let standard = (1..=8).contains(&lanes)
            && width + 4 == 40 * u16::from(lanes)
            && (scale == 2) == (lanes > 6);
        let (template, slots) = match kind {
            RailLoco if standard && (length, height) == (136, 40) => ([136, 40, 36], 1),
            RailDeck if standard && height == 16 && matches!(length, 60 | 120 | 180 | 240) => {
                ([120, 16, 36], (length / 60) as u8)
            }
            RailWagon if scale == 1 && (length, height, width) == (120, 32, 36) => {
                ([120, 32, 36], 1)
            }
            RailBorer if scale == 1 && (length, height, width) == (132, 42, 38) => {
                ([132, 42, 38], 1)
            }
            _ => return None,
        };
        Some(Self {
            scale,
            lanes,
            slots,
            template,
        })
    }

    fn visit(self, kind: RangeUnitKind, mut emit: impl FnMut(Instance)) {
        for lane in 0..self.lanes {
            let at = |dx, section| Instance {
                dx,
                dz: 40 * i16::from(lane),
                section,
                port: lane == 0,
                starboard: lane + 1 == self.lanes,
            };
            if kind != RangeUnitKind::RailDeck || (self.lanes == 1 && self.slots == 2) {
                emit(at(0, Section::Hull));
                continue;
            }
            // Both headstocks are present even on the short, one-bay deck.
            emit(at(0, Section::Rear));
            for bay in 1..self.slots.saturating_sub(1) {
                emit(at(60 * i16::from(bay), Section::Middle));
            }
            emit(at(
                60 * (i16::from(self.slots) - 2),
                if self.slots == 1 {
                    Section::Head
                } else {
                    Section::Front
                },
            ));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Hull,
    Rear,
    Middle,
    Front,
    Head,
}

#[derive(Clone, Copy)]
struct Instance {
    dx: i16,
    dz: i16,
    section: Section,
    port: bool,
    starboard: bool,
}

impl Instance {
    // The two six-cell end strips contain the drawgear armour. The outer
    // four-cell strips of each bay are the sills. A solid never crosses a
    // strip boundary, verified against the actual encoded ownership below.
    fn accepts(self, [x, _, z]: Cell) -> bool {
        use Section::*;
        if self.section == Hull {
            return true;
        }
        if x < 6 {
            return self.section == Rear;
        }
        if x >= 114 {
            return matches!(self.section, Front | Head);
        }
        let bay = if x < 60 {
            matches!(self.section, Rear | Middle)
        } else {
            self.section == Front
        };
        bay && (z >= 4 || self.port) && (z < 32 || self.starboard)
    }

    fn owner(self, p: Cell, coarse: Option<&Coarse>) -> Option<Cell> {
        if !self.accepts(p) {
            return None;
        }
        let ([x, y, z], scale) = match coarse {
            Some(map) => (map.mount(p)?, 2),
            None => (p, 1),
        };
        Some([
            u8::try_from(i16::from(x) + self.dx / scale).ok()?,
            y,
            u8::try_from(i16::from(z) + self.dz / scale).ok()?,
        ])
    }
}

/// Register against the immutable 200 mm source once, never against a damaged
/// body. Otherwise a lost fitting could jump sideways onto a surviving cell.
/// The bank builder samples odd coordinates of the 100 mm motor. Decks
/// instead have independently authored flanges and recessed side panels.
struct Coarse {
    size: Cell,
    cells: Vec<Option<Cell>>,
    // Coarse owner -> all finer cells registered there. Keeps a single
    // detached rivet from walking every face of every lane.
    reverse: Vec<(Cell, Cell)>,
}

impl Coarse {
    fn index(&self, [x, y, z]: Cell) -> usize {
        usize::from(x)
            + usize::from(self.size[0])
                * (usize::from(y) + usize::from(self.size[1]) * usize::from(z))
    }

    fn mount(&self, p: Cell) -> Option<Cell> {
        self.cells[self.index(p.map(|v| v / 2))]
    }

    /// Probe the two outer half-lanes of the real wide deck. At a recessed
    /// panel the nominal edge is air; the web supporting the fitting is one
    /// cell inboard. Keep the same station and height, never an adjacent rib.
    fn deck_mount(deck: &UnitBody, size: Cell, [x, y, z]: Cell) -> Option<Cell> {
        let x = x.clamp(2, size[0] - 3);
        let y = y.max(3);
        let z = z.clamp(1, size[2] - 2);
        let (offset, inner) = if z < size[2] / 2 {
            (0, z + 1)
        } else {
            (deck.vol.nz - size[2], z - 1)
        };
        [z, inner].into_iter().find_map(|k| {
            deck.vol
                .get(x.into(), y.into(), (k + offset).into())
                .then_some([x, y, k])
        })
    }

    fn get(kind: RangeUnitKind, pack: &Pack) -> &'static Self {
        static ENGINES: OnceLock<Coarse> = OnceLock::new();
        static DECK: OnceLock<Coarse> = OnceLock::new();
        let loco = kind == RangeUnitKind::RailLoco;
        let cache = if loco { &ENGINES } else { &DECK };
        cache.get_or_init(|| {
            let size = pack.size.map(|v| v / 2);
            let mut atlas = Self {
                size,
                cells: vec![None; size.into_iter().map(usize::from).product()],
                reverse: Vec::new(),
            };
            // Seven lanes is the first 200 mm variant. Both wide decks
            // repeat the same two 6 m bays and share the same end margins.
            let original = if loco {
                voxel::unit::rail_loco()
            } else {
                voxel::unit::rail_deck(7, 2)
            };
            for &(p, _) in &pack.groups[0].cells {
                let centre = p.map(|v| v / 2);
                let idx = atlas.index(centre);
                if atlas.cells[idx].is_some() {
                    continue;
                }
                atlas.cells[idx] = if !loco {
                    Self::deck_mount(&original, size, centre)
                } else {
                    // Distance ties follow the native X-fastest cell order.
                    let mut best = None;
                    for z in centre[2].saturating_sub(1)..=(centre[2] + 1).min(size[2] - 1) {
                        for y in centre[1].saturating_sub(1)..=(centre[1] + 1).min(size[1] - 1) {
                            for x in centre[0].saturating_sub(1)..=(centre[0] + 1).min(size[0] - 1)
                            {
                                let cell = [x, y, z];
                                let [a, b, c] = cell.map(|k| 2 * usize::from(k) + 1);
                                if original.vol.get(a, b, c) {
                                    let d = (0..3).map(|i| cell[i].abs_diff(centre[i])).sum::<u8>();
                                    if best.is_none_or(|(prev, _)| d < prev) {
                                        best = Some((d, cell));
                                    }
                                }
                            }
                        }
                    }
                    best.map(|(_, cell)| cell)
                };
            }
            for &(p, _) in &pack.groups[0].cells {
                if let Some(owner) = atlas.mount(p) {
                    atlas.reverse.push((owner, p));
                }
            }
            atlas.reverse.sort_unstable();
            atlas
        })
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    kind: RangeUnitKind,
    body: &UnitBody,
    pivot: [f32; 3],
    tint: [f32; 3],
    buffers: &mut [MeshBuf; look::FINISHES],
    present: impl Fn(Cell) -> bool,
    dent: impl Fn(Cell) -> f32,
    selected: Option<&[Cell]>,
) {
    let Some(layout) = Layout::new(kind, body) else {
        return;
    };
    let [assembly] = assemblies(kind) else {
        return;
    };
    if assembly.size != layout.template
        || assembly.segment != HULL
        || assembly.mm != 100
        || selected.is_some_and(<[Cell]>::is_empty)
    {
        return;
    }
    let pack = &assembly.pack;
    let coarse = (layout.scale == 2).then(|| Coarse::get(kind, pack));
    let before = buffers.each_ref().map(|b| b.pos.len());
    let scale = f32::from(layout.scale);
    let mut local = Vec::new();
    layout.visit(kind, |instance| {
        // Preserve the indexed route on small detached chips. One coarse
        // voxel can hold several fine cuts; retain all of their owners.
        let sparse = selected.filter(|s| s.len() < pack.groups[0].cells.len() / 16);
        if let Some(selected) = sparse {
            local.clear();
            let pitch = i16::from(layout.scale);
            for &[x, y, z] in selected {
                let Ok(u) = u8::try_from(i16::from(x) - instance.dx / pitch) else {
                    continue;
                };
                let Ok(w) = u8::try_from(i16::from(z) - instance.dz / pitch) else {
                    continue;
                };
                let owner = [u, y, w];
                if let Some(map) = coarse {
                    let start = map.reverse.partition_point(|(p, _)| *p < owner);
                    for &(p, fine) in &map.reverse[start..] {
                        if p != owner {
                            break;
                        }
                        if instance.accepts(fine) {
                            local.push(fine);
                        }
                    }
                } else if u < pack.size[0] && w < pack.size[2] && instance.accepts(owner) {
                    local.push(owner);
                }
            }
            if local.is_empty() {
                return;
            }
        }
        let offset = [
            pivot[0] * scale - f32::from(instance.dx),
            pivot[1] * scale,
            pivot[2] * scale - f32::from(instance.dz),
        ];
        pack.draw_selected(
            None,
            offset,
            tint,
            buffers,
            |p| instance.owner(p, coarse).is_some_and(&present),
            |p| instance.owner(p, coarse).map_or(0., &dent),
            View::Mesh,
            sparse.map(|_| local.as_slice()),
        );
    });
    if coarse.is_some() {
        for (start, buf) in before.into_iter().zip(buffers.iter_mut()) {
            for p in &mut buf.pos[start..] {
                *p = p.map(|v| v / scale);
            }
        }
    }
    hardware::draw(kind, body, pivot, tint, buffers, present, dent, selected);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::Vec3;
    use voxel::unit::{rail_borer, rail_deck, rail_loco_bank, rail_wagon};
    use RangeUnitKind::*;

    fn verify(kind: RangeUnitKind, body: &UnitBody) {
        assert!(super::super::available(kind));
        let layout = Layout::new(kind, body).unwrap();
        let [part] = assemblies(kind) else {
            panic!("missing {kind:?} Studio package");
        };
        assert_eq!(
            (part.segment, part.size, part.mm),
            (HULL, layout.template, 100)
        );
        let rigid = &part.pack.groups[0];
        let coarse = (layout.scale == 2).then(|| Coarse::get(kind, &part.pack));
        let mut occupied = 0;
        layout.visit(kind, |instance| {
            let previous = occupied;
            for &(p, _) in &rigid.cells {
                if instance.accepts(p) {
                    let owner = instance
                        .owner(p, coarse)
                        .expect("no mount within the coarse neighbourhood");
                    let [x, y, z] = owner.map(usize::from);
                    assert!(
                        body.vol.get(x, y, z),
                        "{kind:?} displaced owner {p:?} -> {owner:?}"
                    );
                    occupied += 1;
                }
            }
            assert!(occupied > previous, "empty section on {kind:?}");
        });
    }

    #[test]
    fn rail_studio_mounts_cover_all_42_native_templates() {
        verify(RailWagon, &rail_wagon());
        verify(RailBorer, &rail_borer());
        for n in 1..=8 {
            verify(RailLoco, &rail_loco_bank(n));
            for slots in 1..=4 {
                verify(RailDeck, &rail_deck(n, slots));
            }
        }
        assert!(!super::super::available(RailLoader));
        assert!(Layout::new(RailWagon, &rail_loco_bank(1)).is_none());
    }

    #[test]
    fn rail_deck_panels_do_not_cross_module_boundaries() {
        let rigid = &assemblies(RailDeck)[0].pack.groups[0];
        let layout = Layout::new(RailDeck, &rail_deck(3, 3)).unwrap();
        layout.visit(RailDeck, |instance| {
            for solid in &rigid.solids {
                let mut portions = solid
                    .portions
                    .iter()
                    .map(|p| instance.accepts(rigid.cells[usize::from(p.owner)].0));
                let included = portions.next().unwrap();
                assert!(
                    portions.all(|v| v == included),
                    "a single solid straddles a deck seam"
                );
            }
        });
    }

    fn render(
        kind: RangeUnitKind,
        body: &UnitBody,
        keep: impl Fn(Cell) -> bool,
        selected: Option<&[Cell]>,
    ) -> [MeshBuf; look::FINISHES] {
        let mut out = std::array::from_fn(|_| MeshBuf::default());
        let pivot = [7.25, 4.5, 2.25];
        super::super::draw(
            kind,
            body,
            None,
            false,
            pivot,
            [0.25; 3],
            &mut out,
            keep,
            |_| 0.,
            selected,
        );
        let dims = Vec3::new(body.vol.nx.into(), body.vol.ny.into(), body.vol.nz.into());
        for buf in &out {
            assert_eq!(buf.pos.len(), buf.col.len());
            assert_eq!(buf.pos.len(), buf.nrm.len());
            assert_eq!(buf.pos.len(), buf.tan.len());
            assert_eq!(buf.pos.len(), buf.uv.len());
            assert!(buf.idx.iter().all(|i| (*i as usize) < buf.pos.len()));
            for (&p, &n) in buf.pos.iter().zip(&buf.nrm) {
                let v = Vec3::from_array(p) + Vec3::from_array(pivot);
                assert!(
                    v.cmpge(Vec3::ZERO).all() && v.cmple(dims + Vec3::Y).all(),
                    "{kind:?} surface {v:?} outside {dims:?}"
                );
                assert!(Vec3::from_array(n).is_normalized());
            }
        }
        out
    }

    fn compare_chip(kind: RangeUnitKind, body: &UnitBody, sample: Cell) {
        let chip = |p| p == sample;
        let full_scan = render(kind, body, chip, None);
        let sparse = render(kind, body, chip, Some(&[sample]));
        assert!(
            sparse.iter().any(|b| !b.idx.is_empty()),
            "{kind:?} missing chip {sample:?}"
        );
        for (a, b) in full_scan.iter().zip(&sparse) {
            assert_eq!(a.idx, b.idx);
            assert_eq!(a.pos, b.pos);
            assert_eq!(a.col, b.col);
        }
    }

    #[test]
    fn rail_studio_recessed_sills_retain_both_sides_of_the_coarse_registration() {
        let pack = &assemblies(RailDeck)[0].pack;
        let map = Coarse::get(RailDeck, pack);
        // Two fine rows on each web must have the same coarse owner,
        // including both sets of slices in the detached-fragment index.
        for x in [8, 68] {
            for (z, inner) in [(2, 2), (33, 15)] {
                let owner = [x / 2, 5, inner];
                for y in [10, 11] {
                    let p = [x, y, z];
                    assert_eq!(map.mount(p), Some(owner));
                    assert!(map.reverse.binary_search(&(owner, p)).is_ok());
                }
            }
        }
        let body = rail_deck(8, 3);
        let width = body.vol.nz;
        // A repeated middle bay and a shifted nose bay on opposite sides.
        for (x, edge, web) in [(34, 1, 2), (64, width - 2, width - 3)] {
            assert!(!body.vol.get(x.into(), 5, edge.into()));
            assert!(body.vol.get(x.into(), 5, web.into()));
            compare_chip(RailDeck, &body, [x, 5, web]);
        }
    }

    #[test]
    fn rail_studio_fragments_follow_fine_and_coarse_owners() {
        for (kind, body) in [
            (RailLoco, rail_loco_bank(1)),
            (RailBorer, rail_borer()),
            (RailWagon, rail_wagon()),
            (RailDeck, rail_deck(3, 3)),
            (RailDeck, rail_deck(8, 1)),
            (RailLoco, rail_loco_bank(7)),
        ] {
            let layout = Layout::new(kind, &body).unwrap();
            let pack = &assemblies(kind)[0].pack;
            let coarse = (layout.scale == 2).then(|| Coarse::get(kind, pack));
            let mut sample = None;
            layout.visit(kind, |instance| {
                sample = pack.groups[0]
                    .cells
                    .iter()
                    .find_map(|&(p, _)| instance.owner(p, coarse));
            });
            compare_chip(kind, &body, sample.unwrap());
            assert!(render(kind, &body, |_| false, None)
                .iter()
                .all(|b| b.pos.is_empty()));
        }
    }

    #[test]
    fn rail_studio_whole_and_single_hub_keep_valid_geometry() {
        for (kind, body) in [
            (RailLoco, rail_loco_bank(1)),
            (RailBorer, rail_borer()),
            (RailWagon, rail_wagon()),
            (RailDeck, rail_deck(3, 3)),
        ] {
            let mesh = render(kind, &body, |_| true, None);
            assert!(mesh.iter().filter(|b| !b.idx.is_empty()).count() >= 5);
            assert!(mesh[look::Finish::Plate as usize].idx.len() > 0);
        }
        let hub = [25, 4, 31];
        let loco = rail_loco_bank(1);
        assert!(loco.vol.get(25, 4, 31));
        let piece = render(RailLoco, &loco, |p| p == hub, Some(&[hub]));
        assert!(piece.iter().any(|b| !b.idx.is_empty()));
        let mut stripped = std::array::from_fn(|_| MeshBuf::default());
        super::super::draw(
            RailLoco,
            &loco,
            None,
            true,
            [0.; 3],
            [1.; 3],
            &mut stripped,
            |_| true,
            |_| 0.,
            None,
        );
        assert!(
            stripped.iter().all(|b| b.pos.is_empty()),
            "duplicate rail hardware above the split"
        );
    }
}
