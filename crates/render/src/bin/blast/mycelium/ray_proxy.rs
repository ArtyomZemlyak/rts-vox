//! The network draw mesh remains the single source of positions and colour.
//! Store one tag per emitted primitive. Only the ray collector, after culling
//! and preflight, expands a changed page into a temporary CPU-only mesh.
use super::*;
use bevy::mesh::VertexAttributeValues;

#[derive(Clone, Copy)]
pub(super) enum Piece {
    Bud,
    Cross,
    Through,
    Start,
    End,
    Both,
}

impl Piece {
    pub(super) fn mantle(start: bool, end: bool) -> Self {
        match (start, end) {
            (false, false) => Self::Through,
            (true, false) => Self::Start,
            (false, true) => Self::End,
            (true, true) => Self::Both,
        }
    }

    // Input vertices, output triangles. The two optional centres follow
    // the rings in Skin::mantle. A capped Skin::sweep has two centres.
    fn layout(self) -> (usize, usize) {
        match self {
            Self::Bud => (5 * 6 + 2, 8),
            Self::Cross => (2 * 4 + 2, 4),
            Self::Through => (24, 6),
            Self::Start | Self::End => (25, 7),
            Self::Both => (26, 8),
        }
    }
}

#[derive(Component, Default, Clone)]
pub(crate) struct Plan {
    pieces: Vec<Piece>,
    sweeps: Vec<(u16, u16)>,
    faces: usize,
}

impl Plan {
    pub(super) fn piece_count(&self) -> usize { self.pieces.len() }

    // Only network pages, never contact sweeps, use this operation.
    // Preserve every piece in draw order. The source still owns all
    // positions and colours and is checked by build() at admission.
    pub(super) fn append_pieces(&mut self, prior: &Self, range: std::ops::Range<usize>) {
        debug_assert!(prior.sweeps.is_empty() && self.sweeps.is_empty());
        let pieces = &prior.pieces[range];
        self.faces += pieces.iter().map(|piece| piece.layout().1).sum::<usize>();
        self.pieces.extend_from_slice(pieces);
    }

    pub(super) fn record(&mut self, piece: Piece, emitted: usize) {
        // A degenerate sweep returned early. It must not shift later offsets.
        if emitted == 0 { return; }
        debug_assert_eq!(piece.layout().0, emitted);
        self.pieces.push(piece);
        self.faces += piece.layout().1;
    }

    // A hull contact emits independently capped sweeps. No chord ever spans
    // a missing plate. The source builder bounds these counts by 144 and 11.
    pub(crate) fn contact(&mut self, rows: usize, sides: u32) {
        self.sweeps.push((rows as u16, sides as u16));
        self.faces += 6 * rows;
    }

    pub(crate) fn faces(&self) -> usize { self.faces }

    pub(crate) fn build(&self, source: &Mesh) -> Option<Mesh> {
        let VertexAttributeValues::Float32x3(p) =
            source.try_attribute(Mesh::ATTRIBUTE_POSITION).ok()? else { return None };
        let VertexAttributeValues::Float32x4(c) =
            source.try_attribute(Mesh::ATTRIBUTE_COLOR).ok()? else { return None };
        if p.len() != c.len() || self.faces == 0 { return None; }
        let count = if self.sweeps.is_empty() {
            self.pieces.len() * 6
        } else {
            self.faces / 2 + 2 * self.sweeps.len()
        };
        let mut xyz = Vec::with_capacity(count);
        let mut color = Vec::with_capacity(xyz.capacity());
        let mut index = Vec::with_capacity(self.faces * 3);
        let mut at = 0;
        for &piece in &self.pieces {
            let end = at + piece.layout().0;
            let pos = p.get(at..end)?;
            let rgb = c.get(at..end)?;
            let offset = xyz.len() as u32;
            let mut take = |i: usize| {
                xyz.push(pos[i]);
                color.push(rgb[i]);
            };
            let mut emit = |ix: &[u32]| index.extend(ix.iter().map(|&i| i + offset));
            match piece {
                Piece::Bud => {
                    // Centre ring and both real tip centres. No links between
                    // neighbouring buds, even on a disconnected island.
                    for i in [12, 13, 15, 16, 30, 31] { take(i); }
                    for i in 0..4 {
                        let j = (i + 1) % 4;
                        emit(&[4, j, i, 5, i, j]);
                    }
                }
                Piece::Cross => {
                    // Two double-sided sheets along the original diameters.
                    // Never bridge an alternate edge to the next main run.
                    for i in 0..8 { take(i); }
                    emit(&[0, 2, 6, 0, 6, 4, 1, 3, 7, 1, 7, 5]);
                }
                _ => {
                    // Ring reversal swaps 5 and 7, leaving 0 invariant. Use
                    // the actual crest and widest points on both sides.
                    for i in [0, 5, 7, 12, 17, 19] { take(i); }
                    emit(&[0, 1, 4, 0, 4, 3, 1, 2, 5, 1, 5, 4, 2, 0, 3, 2, 3, 5]);
                    if matches!(piece, Piece::Start | Piece::Both) { emit(&[0, 2, 1]); }
                    if matches!(piece, Piece::End | Piece::Both) { emit(&[3, 4, 5]); }
                }
            }
            at = end;
        }
        for &(rows, sides) in &self.sweeps {
            let (rows, sides) = (rows as usize, sides as usize);
            if rows < 2 || sides < 3 { return None; }
            let end = at + rows * sides + 2;
            let pos = p.get(at..end)?;
            let rgb = c.get(at..end)?;
            let mut take = |i: usize| {
                let id = xyz.len() as u32;
                xyz.push(pos[i]);
                color.push(rgb[i]);
                id
            };
            // The source emits the root centre just after ring zero. The
            // opposite centre follows the last ring and anchors its tip.
            let root = take(sides);
            let tip = take(rows * sides + 1);
            let wing = (sides + 1) / 3;
            let mut last = [0; 3];
            for row in 0..rows {
                let start = row * sides + usize::from(row != 0);
                let ring = [0, wing, sides - wing].map(|i| take(start + i));
                for j in 0..3 {
                    let k = (j + 1) % 3;
                    if row == 0 {
                        index.extend([root, ring[k], ring[j]]);
                    } else {
                        index.extend([last[j], last[k], ring[k], last[j], ring[k], ring[j]]);
                    }
                    if row + 1 == rows {
                        index.extend([tip, ring[j], ring[k]]);
                    }
                }
                last = ring;
            }
            at = end;
        }
        if at != p.len() || index.len() != self.faces * 3 { return None; }
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::MAIN_WORLD);
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, xyz);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, color);
        mesh.insert_indices(Indices::U32(index));
        Some(mesh)
    }
}

#[cfg(test)]
pub(crate) fn sample(x: f32) -> (Mesh, Plan) {
    let mut skin = Skin::default();
    let mut plan = Plan::default();
    let p = Vec3::new(x, 0.5, 3.);
    skin.mantle([(p, 0.6, IVORY), (p + Vec3::X, 0.9, GOLD)], [None; 2]);
    plan.record(Piece::Both, skin.xyz.len());
    (skin.finish().0, plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use render::gas::water_rays::Surface;

    fn positions(mesh: &Mesh) -> &[[f32; 3]] {
        let Some(VertexAttributeValues::Float32x3(p)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else { panic!("missing proxy positions") };
        p
    }

    #[test]
    fn mycelium_proxy_keeps_the_reversed_seam_and_actual_caps() {
        let a = (Vec3::new(501.5, 20.32, 741.5), 0.59, IVORY);
        let b = (a.0 + Vec3::X, 1.37, GOLD);
        let axis = Vec3::new(1., 0.31, 0.12).normalize();
        let ring = |reverse| {
            let mut skin = Skin::default();
            let mut plan = Plan::default();
            if reverse {
                skin.mantle([b, a], [None, Some(-axis)]);
            } else {
                skin.mantle([a, b], [Some(axis), None]);
            }
            plan.record(Piece::mantle(reverse, !reverse), skin.xyz.len());
            let source = skin.finish().0;
            let proxy = plan.build(&source).unwrap();
            assert_eq!(Surface::read(&proxy).unwrap().len(), 7);
            let p = positions(&proxy);
            for (i, j) in [0, 5, 7, 12, 17, 19].into_iter().enumerate() {
                assert_eq!(p[i], positions(&source)[j]);
            }
            if reverse { [p[3], p[5], p[4]] } else { [p[0], p[1], p[2]] }
        };
        assert_eq!(ring(false), ring(true));
        let (source, plan) = sample(1.);
        let proxy = plan.build(&source).unwrap();
        assert_eq!(Surface::face_capacity(&source), Some(48));
        assert_eq!(Surface::read(&proxy).unwrap().len(), 8);
        assert!(plan.build(&proxy).is_none());
    }

    #[test]
    fn mycelium_proxy_preserves_islands_and_never_joins_a_skipped_edge() {
        let mut skin = Skin::default();
        let mut plan = Plan::default();
        let a = Vec3::new(43., 2., 13.);
        skin.bud(a, Vec3::Y * 0.37, 0.5, GOLD, 6);
        plan.record(Piece::Bud, skin.xyz.len());
        let base = skin.xyz.len();
        skin.strand(&[(a, 0.1), (a, 0.1)], 4, GOLD, GOLD);
        plan.record(Piece::Cross, skin.xyz.len() - base);
        let b = a + Vec3::X * 10.;
        skin.strand(&[(b, 0.1), (b + Vec3::Z, 0.1)], 4, GOLD, GOLD);
        plan.record(Piece::Cross, skin.xyz.len() - base);
        let proxy = plan.build(&skin.finish().0).unwrap();
        assert_eq!(Surface::read(&proxy).unwrap().len(), 8 + 4);
        let ix = proxy.indices().unwrap().iter().collect::<Vec<_>>();
        for tri in ix.chunks_exact(3) {
            assert!(tri.iter().all(|&i| i < 6) || tri.iter().all(|&i| i >= 6));
        }
    }
}
