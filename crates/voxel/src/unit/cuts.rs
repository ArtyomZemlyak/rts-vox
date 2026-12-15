//! Explicit cell planes. A shape is permanent template data. Removing a cell
//! only changes occupancy, so repairing it recovers the original plane.
use super::UnitBody;
use fx::Fx;
use std::sync::Arc;

impl UnitBody {
    pub fn has_cuts(&self) -> bool {
        self.cuts.is_some()
    }

    pub fn cut_at(&self, x: usize, y: usize, z: usize) -> u8 {
        self.cuts.as_ref().map_or(0, |v| v[self.idx(x, y, z)])
    }

    pub fn set_cut(&mut self, x: usize, y: usize, z: usize, code: u8) {
        assert!((1..=5).contains(&code) && self.vol.get(x, y, z));
        let i = self.idx(x, y, z);
        let n = self.finish.len();
        let data = self.cuts.get_or_insert_with(|| Arc::new(vec![0; n]));
        Arc::make_mut(data)[i] = code;
        self.mix_edit(21, ((i as u64) << 8) | u64::from(code));
    }

    /// Intersect a segment in body-local cell coordinates with a cell whose
    /// upper surface is a plane. Tangencies have no material thickness.
    pub fn cut_entry(&self, cell: [u8; 3], from: [Fx; 3], to: [Fx; 3]) -> Option<Fx> {
        let [x, y, z] = cell.map(usize::from);
        let code = self.cut_at(x, y, z);
        let start = std::array::from_fn::<_, 3, _>(|i| from[i].sub(Fx::from_int(cell[i].into())));
        let d = std::array::from_fn::<_, 3, _>(|i| to[i].sub(from[i]));
        let (mut lo, mut hi) = (Fx::ZERO, Fx::ONE);
        // Keep p + t*q >= 0. Avoid a division for planes that do not cross.
        let mut clip = |p: Fx, q: Fx| {
            let end = p.add(q);
            if p < Fx::ZERO && end < Fx::ZERO {
                return false;
            }
            if p < Fx::ZERO {
                lo = lo.max(Fx::ZERO.sub(p).div(q));
            } else if end < Fx::ZERO {
                hi = hi.min(Fx::ZERO.sub(p).div(q));
            }
            lo < hi
        };
        for axis in 0..3 {
            if !clip(start[axis], d[axis]) || !clip(Fx::ONE.sub(start[axis]), Fx::ZERO.sub(d[axis]))
            {
                return None;
            }
        }
        let [a, b, c] = cut_plane(code).map(Fx::from_int);
        let p = a
            .mul(start[0])
            .add(b.mul(start[2]))
            .add(c)
            .sub(start[1].mul(Fx::from_int(2)));
        let q = a.mul(d[0]).add(b.mul(d[2])).sub(d[1].mul(Fx::from_int(2)));
        if p == Fx::ZERO && q == Fx::ZERO {
            return None;
        }
        clip(p, q).then_some(lo)
    }
}

/// Twice the filled height is a*x + b*z + c on the unit square.
/// 0 cube, 1 half slab, 2/3 increasing/decreasing X, 4/5 increasing/decreasing Z.
pub fn cut_plane(code: u8) -> [i32; 3] {
    match code {
        1 => [0, 0, 1],
        2 => [2, 0, 0],
        3 => [-2, 0, 2],
        4 => [0, 2, 0],
        5 => [0, -2, 2],
        _ => [0, 0, 2],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_side_of_a_cut_is_air_in_both_directions() {
        let pt = |x, y, z| [x, y, z].map(|n| Fx::from_ratio(n, 4));
        for code in 1..=5 {
            let mut b = UnitBody::new(1, 1, 1, 1);
            b.set(0, 0, 0, crate::Part::Armour);
            b.set_cut(0, 0, 0, code);
            let (x, z) = match code {
                3 => (3, 1),
                5 => (1, 3),
                _ => (1, 1),
            };
            let (a, c) = (pt(x, 3, z), pt(x, 4, z));
            assert_eq!(b.cut_entry([0; 3], a, c), None);
            assert_eq!(b.cut_entry([0; 3], c, a), None);
            assert_eq!(
                b.cut_entry([0; 3], c, pt(x, 0, z)),
                Some(Fx::from_ratio(if code == 1 { 2 } else { 3 }, 4))
            );
            let old = b.clone();
            b.remove(0, 0, 0);
            b.set(0, 0, 0, crate::Part::Armour);
            assert_eq!(old.cut_at(0, 0, 0), b.cut_at(0, 0, 0));
        }
    }
}
