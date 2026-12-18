//! An immutable, local assembly. Every living cell still occupies exactly
//! one original voxel. A joint is a set of *faces*, not extra matter or HP.
//! Losing either endpoint of a face opens it, including on a restored save.
mod retention;

use super::unit::UnitVol;
use crate::impact::Cell;
use retention::SeamRule;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveGear {
    name: String,
    total: u32,
    words: Vec<(usize, u64)>,
}

impl DriveGear {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn total(&self) -> u32 {
        self.total
    }
    #[inline]
    pub fn count(&self, cols: &[u64]) -> u32 {
        self.words
            .iter()
            .map(|&(w, mask)| (cols.get(w).copied().unwrap_or(0) & mask).count_ones())
            .sum()
    }
}

pub struct Joints {
    /// Primary mounts carrying the base frame release when *all* its core
    /// seeds are gone. Internal subassembly bonds remain effective.
    pub release_base: bool,
    /// Optional physical carrier frame (0 = root, k = segment k - 1) when an
    /// animation attaches a limb segment to root instead of its carrier.
    pub mount_parent: Option<u8>,
    /// Minimum live `(parent, child)` mount pairs required to keep the segment.
    pub mount_min: u16,
    size: Cell,
    words: usize,
    // At the smaller endpoint of an axis-aligned pair. All faces inside
    // one component pass. Between components only the authored pins pass.
    closed: [Vec<u64>; 3],
    retention: Vec<SeamRule>,
    owners: Vec<u8>,
    names: Vec<String>,
    pins: Vec<(Cell, u8)>,
    // Optional real attachment pairs in the parent and child local grids.
    mount: Vec<(Cell, Cell)>,
    drive: Vec<DriveGear>,
}

impl Joints {
    /// Owners are x-fast. A volume containing a single named limb can omit
    /// ownership and face masks entirely, and just carry its mount.
    pub fn bind(
        v: &UnitVol,
        names: Vec<String>,
        mut owners: Vec<u8>,
        pins: Vec<(Cell, u8)>,
        mount: Vec<(Cell, Cell)>,
    ) -> Result<Self, String> {
        let size = [v.nx, v.ny, v.nz];
        if names.is_empty()
            || names.len() > 255
            || owners.len() != size.map(usize::from).iter().product::<usize>()
            || owners.iter().any(|&id| usize::from(id) >= names.len())
        {
            return Err("invalid assembly owners".into());
        }
        let count = names.len();
        if count == 1 {
            owners = vec![];
        }
        let mut map = Self {
            release_base: false,
            mount_parent: None,
            mount_min: 1,
            size,
            words: v.words as usize,
            closed: std::array::from_fn(|_| {
                if count > 1 {
                    vec![0; v.cols.len()]
                } else {
                    vec![]
                }
            }),
            retention: Vec::new(),
            owners,
            names,
            pins,
            mount,
            drive: Vec::new(),
        };
        if count > 1 {
            let mut used = vec![false; count];
            for z in 0..v.nz {
                for y in 0..v.ny {
                    for x in 0..v.nx {
                        let p = [x, y, z];
                        if !present(v, p) {
                            continue;
                        }
                        let a = map.owner(p);
                        used[usize::from(a)] = true;
                        for axis in 0..3 {
                            let mut q = p;
                            q[axis] += 1;
                            if q[axis] < size[axis] && present(v, q) && map.owner(q) != a {
                                let word = map.word(p);
                                map.closed[axis][word] |= 1u64 << (x % 64);
                            }
                        }
                    }
                }
            }
            if used.contains(&false) {
                return Err("empty assembly member".into());
            }
        }
        for &(at, axis) in &map.pins {
            let a = usize::from(axis);
            if a >= 3 || !map.contains(at) || !map.blocked(at, a) {
                return Err("pin must bridge two different occupied members exactly once".into());
            }
            let w = map.word(at);
            map.closed[a][w] &= !(1u64 << (at[0] % 64));
        }
        for &(_, q) in &map.mount {
            if !map.contains(q) || !present(v, q) {
                return Err("invalid child anchor".into());
            }
        }
        Ok(map)
    }

    /// Bind sparse per-column occupancy masks for named running gear members.
    pub fn bind_drive(&mut self, v: &UnitVol, drive: &[String]) -> Result<(), String> {
        if !self.matches(v) || drive.len() > 8 {
            return Err("invalid drive binding".into());
        }
        let mut seen = [false; 255];
        let mut gears = Vec::with_capacity(drive.len());
        for name in drive {
            let Some(id) = self.names.iter().position(|n| n == name) else {
                return Err(format!("unknown drive gear {name}"));
            };
            if seen[id] {
                return Err(format!("duplicate drive gear {name}"));
            }
            seen[id] = true;
            let mut words = Vec::new();
            let mut total = 0u32;
            if self.owners.is_empty() {
                for (w, &bits) in v.cols.iter().enumerate() {
                    if bits != 0 {
                        total += bits.count_ones();
                        words.push((w, bits));
                    }
                }
            } else {
                let target = id as u8;
                let (nx, ny, nz) = (usize::from(v.nx), usize::from(v.ny), usize::from(v.nz));
                for z in 0..nz {
                    for y in 0..ny {
                        let row = (z * ny + y) * nx;
                        let base = (z * ny + y) * self.words;
                        for wx in 0..self.words {
                            let occ = v.cols[base + wx];
                            if occ == 0 {
                                continue;
                            }
                            let x0 = wx * 64;
                            let mut mask = 0u64;
                            for x in x0..(x0 + 64).min(nx) {
                                let bit = 1u64 << (x - x0);
                                if occ & bit != 0 && self.owners[row + x] == target {
                                    mask |= bit;
                                }
                            }
                            if mask != 0 {
                                total += mask.count_ones();
                                words.push((base + wx, mask));
                            }
                        }
                    }
                }
            }
            if total == 0 {
                return Err(format!("empty drive gear {name}"));
            }
            gears.push(DriveGear {
                name: name.clone(),
                total,
                words,
            });
        }
        self.drive = gears;
        Ok(())
    }
    pub fn drive(&self) -> &[DriveGear] {
        &self.drive
    }
    pub fn names(&self) -> &[String] {
        &self.names
    }
    pub fn pins(&self) -> &[(Cell, u8)] {
        &self.pins
    }
    pub fn mount(&self) -> &[(Cell, Cell)] {
        &self.mount
    }
    pub fn has_seams(&self) -> bool {
        !self.owners.is_empty()
    }
    pub fn owner(&self, [x, y, z]: Cell) -> u8 {
        if self.owners.is_empty() {
            return 0;
        }
        self.owners[usize::from(x)
            + usize::from(self.size[0])
                * (usize::from(y) + usize::from(self.size[1]) * usize::from(z))]
    }
    fn contains(&self, c: Cell) -> bool {
        (0..3).all(|a| c[a] < self.size[a])
    }
    fn word(&self, [x, y, z]: Cell) -> usize {
        (usize::from(z) * usize::from(self.size[1]) + usize::from(y)) * self.words
            + usize::from(x) / 64
    }
    fn blocked(&self, c: Cell, axis: usize) -> bool {
        self.has_seams() && self.closed[axis][self.word(c)] & (1u64 << (c[0] % 64)) != 0
    }
    /// For component extraction across a face in either direction.
    pub fn joins(&self, c: Cell, q: Cell, axis: usize) -> bool {
        !self.blocked(if c[axis] < q[axis] { c } else { q }, axis)
    }
    #[inline]
    pub(super) fn stops(&self, axis: usize, word: usize) -> u64 {
        self.closed[axis][word]
    }
    pub(super) fn matches(&self, v: &UnitVol) -> bool {
        self.size == [v.nx, v.ny, v.nz] && self.words == v.words as usize
    }
}
fn present(v: &UnitVol, [x, y, z]: Cell) -> bool {
    v.get(usize::from(x), usize::from(y), usize::from(z))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topo::components::UnitComponents;
    use crate::topo::unit::{joint_connectivity, CoreBufs};

    fn gates(nx: u8, ny: u8, nz: u8) -> (UnitVol, Joints) {
        let mut v = UnitVol::new(nx, ny, nz);
        let mut owners = vec![];
        let mut pins = vec![];
        let cut = nx.min(65) - 1;
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    v.set(x as usize, y as usize, z as usize, true);
                    owners.push(u8::from(x >= cut) + 2 * u8::from(y >= 2) + 4 * u8::from(z >= 2));
                    let c = [x, y, z];
                    for (axis, at) in [cut, 2, 2].into_iter().enumerate() {
                        if c[axis] + 1 == at
                            && (usize::from(x) + usize::from(y) + usize::from(z)) % 5 == 1
                        {
                            pins.push((c, axis as u8));
                        }
                    }
                }
            }
        }
        let j = Joints::bind(
            &v,
            (0..8).map(|i| i.to_string()).collect(),
            owners,
            pins,
            vec![],
        )
        .unwrap();
        (v, j)
    }

    #[test]
    fn word_boundaries_and_disconnected_pins_match_cell_reference() {
        for nx in [11, 64, 65, 123, 128, 171, 214, 255] {
            let (mut v, j) = gates(nx, 5, 4);
            let mut rng = 1346789u32;
            let mut b = CoreBufs::new();
            for step in 0..10 {
                for _ in 0..usize::from(nx) * 2 {
                    let mut sample = |n: u8| {
                        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                        (rng >> 16) as usize % usize::from(n)
                    };
                    v.set(sample(nx), sample(5), sample(4), false);
                }
                let seeds = [[0, 0, 0], [nx - 1, 4, 3], [nx - 2, 0, 0]];
                let (cs, sockets): (u8, &[Cell]) = if step % 2 == 0 {
                    (1, &seeds[1..])
                } else {
                    (0, &seeds)
                };
                let report = joint_connectivity(&v, &mut b, (0, 0, 0), cs, sockets, &j);
                let mut expected = UnitVol::new(nx, 5, 4);
                let mut front = seeds.to_vec();
                while let Some(c) = front.pop() {
                    if !present(&v, c) || present(&expected, c) {
                        continue;
                    }
                    expected.set(c[0] as usize, c[1] as usize, c[2] as usize, true);
                    for a in 0..3 {
                        for inc in [1u8, 255] {
                            let mut q = c;
                            q[a] = q[a].wrapping_add(inc);
                            if !j.contains(q) {
                                continue;
                            }
                            let (lo, hi) = (c.min(q), c.max(q));
                            if j.owner(lo) == j.owner(hi)
                                || (usize::from(lo[0]) + usize::from(lo[1]) + usize::from(lo[2]))
                                    % 5
                                    == 1
                            {
                                front.push(q);
                            }
                        }
                    }
                }
                assert_eq!(b.reached_cols(), &expected.cols, "nx {nx}, step {step}");
                assert_eq!(report.attached, expected.solid_count());
                assert_eq!(report.detached, v.solid_count() - expected.solid_count());
            }
        }
    }

    #[test]
    fn cut_across_x_word_63_cannot_weld_back_in_the_debris_queue() {
        let mut v = UnitVol::new(67, 2, 1);
        for x in 0..67 {
            for y in 0..2 {
                v.set(x, y, 0, true);
            }
        }
        let ids = (0..134).map(|i| u8::from(i % 67 >= 64)).collect::<Vec<_>>();
        let names = vec!["hull".into(), "pad".into()];
        let joint = ([63, 1, 0], 0);
        let mut b = CoreBufs::new();
        for bad in [
            vec![joint, joint],
            vec![([64, 0, 0], 0)],
            vec![([67, 0, 0], 0)],
            vec![([63, 0, 0], 3)],
        ] {
            assert!(Joints::bind(&v, names.clone(), ids.clone(), bad, vec![]).is_err());
        }
        let j = Joints::bind(&v, names, ids, vec![joint], vec![]).unwrap();
        for seed in [(0, 0, 0), (66, 1, 0)] {
            assert_eq!(
                joint_connectivity(&v, &mut b, seed, 1, &[], &j).attached,
                134
            );
        }
        v.set(63, 1, 0, false);
        assert_eq!(
            joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j).detached,
            6
        );
        assert_eq!(
            joint_connectivity(&v, &mut b, (66, 1, 0), 1, &[], &j).attached,
            6
        );
        let mut scan = UnitComponents::new(v);
        let mut counts = vec![];
        while !scan.finished() {
            for p in scan.advance_joined(&mut 1, |a, b, k| j.joins(a, b, k)) {
                counts.push(p.len());
            }
        }
        assert_eq!(counts, [127, 6]);
    }

    #[test]
    fn drive_masks_track_exact_occupancy_and_reject_bad_names() {
        let mut v = UnitVol::new(67, 2, 1);
        for x in 0..67 {
            for y in 0..2 {
                v.set(x, y, 0, true);
            }
        }
        let ids = (0..134).map(|i| u8::from(i % 67 >= 64)).collect::<Vec<_>>();
        let names = vec!["hull".into(), "pad".into()];
        let mut j = Joints::bind(&v, names, ids, vec![([63, 1, 0], 0)], vec![]).unwrap();
        assert!(j.bind_drive(&v, &["missing".into()]).is_err());
        assert!(j.bind_drive(&v, &["pad".into(), "pad".into()]).is_err());
        j.bind_drive(&v, &["pad".into()]).unwrap();
        assert_eq!(j.drive().len(), 1);
        assert_eq!(j.drive()[0].total(), 6);
        assert_eq!(j.drive()[0].count(&v.cols), 6);
        v.set(64, 0, 0, false);
        v.set(65, 1, 0, false);
        assert_eq!(j.drive()[0].count(&v.cols), 4);
        let mut b = CoreBufs::new();
        v.set(63, 1, 0, false);
        joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j);
        assert_eq!(j.drive()[0].count(b.reached_cols()), 0);

        let mut single = UnitVol::new(3, 2, 1);
        single.set(0, 0, 0, true);
        single.set(2, 1, 0, true);
        let mut sj = Joints::bind(&single, vec!["wheel".into()], vec![0; 6], vec![], vec![])
            .unwrap();
        sj.bind_drive(&single, &["wheel".into()]).unwrap();
        assert_eq!(sj.drive()[0].total(), 2);
        single.set(2, 1, 0, false);
        assert_eq!(sj.drive()[0].count(&single.cols), 1);
    }
}
