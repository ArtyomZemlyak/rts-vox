//! Restore the two quantities an authored roster can put into one pile.
//! Density-based cells price the volume in the ledger. Legacy hulls keep
//! one stock quantum per cell and apply volume only to the physical mass.
use super::*;

#[derive(Clone, Copy, Default)]
struct Rates {
    legacy: Option<(u64, u64)>,
    volumetric: Option<(u64, u64)>,
}
impl Rates {
    fn add(&mut self, units: u64, mass: u64, configured: bool) {
        if !configured {
            self.legacy = Some((units, mass));
        } else {
            let (min, max) = self.volumetric.unwrap_or((units, units));
            self.volumetric = Some((min.min(units), max.max(units)));
        }
    }

    fn matches(self, count: u32, held: u64, grams: u64, ratio: u32) -> bool {
        let n = i128::from(count);
        let h = i128::from(held);
        let k = i128::from(ratio);
        let gap = i128::from(grams) - h * k;
        let Some((units, mass)) = self.legacy else {
            return gap == 0;
        };
        let u = i128::from(units);
        let delta = i128::from(mass) - u * k;
        // Old and new quanta coincide at the world cell size. The normal
        // stock bounds in the caller still apply.
        if delta == 0 {
            return gap == 0;
        }
        // Joining resting pieces preserves both totals and requires equal
        // cell size and paint, but may mix kinds. The mass difference fixes
        // the exact number of legacy cells, including on a 200 mm walker.
        if gap % delta != 0 {
            return false;
        }
        let legacy = gap / delta;
        if !(0..=n).contains(&legacy) {
            return false;
        }
        let rest = n - legacy;
        let remaining = h - u * legacy;
        if rest == 0 {
            return remaining == 0;
        }
        let Some((lo, hi)) = self.volumetric else {
            return false;
        };
        (rest * i128::from(lo)..=rest * i128::from(hi)).contains(&remaining)
    }
}

pub(super) struct Stock(std::collections::BTreeMap<u16, Rates>);

impl Stock {
    pub(super) fn for_roster(m: &Matter, units: &[RangeUnit]) -> Self {
        let mut stock = Self(Default::default());
        for (slot, u) in units.iter().enumerate() {
            let configured = m.body_densities[u.kind.index()] != 0;
            for (part, body) in std::iter::once(&u.body)
                .chain(u.body.segments.iter().map(|s| &s.body))
                .enumerate()
            {
                stock.0.entry(body.mm).or_default().add(
                    m.body_quantum(slot, part),
                    m.body_mass(slot, part),
                    configured,
                );
            }
        }
        stock
    }

    pub(super) fn accepts(&self, m: &Matter, f: &Fragment, held: u64) -> bool {
        let n = u64::from(f.count);
        let ratio = m.tuning.density_kg_m3_per_density;
        if held < n || held > n * u64::from(modding::MAX_DENSITY) * 512 {
            return false;
        }
        if let Some(chunk) = f.chunk.as_ref().filter(|c| c.prior_kil() == 0) {
            // A panel, unlike a pile, has a traceable owner. Prefer that
            // slot's original accounting rule to any other hull of this size.
            let slot = usize::from(chunk.template);
            let part = chunk.segment.map_or(0, |v| usize::from(v) + 1);
            let Some(q) = m.body_quanta.get(slot).and_then(|v| v.get(part)) else {
                return false;
            };
            let Some(g) = m.body_masses.get(slot).and_then(|v| v.get(part)) else {
                return false;
            };
            return q.checked_mul(n) == Some(held) && g.checked_mul(n) == Some(f.mass_g);
        }
        self.0
            .get(&f.mm)
            .copied()
            .unwrap_or_default()
            .matches(f.count, held, f.mass_g, ratio)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use modding::range::RangeUnitKind;
    use modding::range_economy::RangeEconomy;

    #[test]
    fn density_mixed_pile_requires_a_whole_number_of_each_cell() {
        let mut rates = Rates::default();
        rates.add(785, 62800, false);
        rates.add(210 * 8, 210 * 8 * 10, true);
        assert!(rates.matches(3, 785 + 2 * 1680, 62800 + 2 * 16800, 10));
        assert!(!rates.matches(3, 785 + 2 * 1680, 62801 + 2 * 16800, 10));
        assert!(!rates.matches(3, 785 + 2 * 1680, 62800 + 2 * 16800 + 54950, 10));
        let mut small = Rates::default();
        small.add(785, 981, false);
        assert!(small.matches(2, 1570, 1962, 10));
        assert!(!small.matches(2, 1570, 1963, 10));
    }

    #[test]
    fn density_mixed_roster_keeps_spider_volume_and_rejects_invalid_mass() {
        let econ=RangeEconomy::from_ron("(dig_edits_in_flight:256,kinds:[(kind:Crawler,tank:160000000,dig_reach:120,dig_radius:28,dig_edits_per_tick:32,body_density:210)])").unwrap();
        let mut units = vec![
            RangeUnit::original_kind(RangeUnitKind::Spider, [250, 48, 250]),
            RangeUnit::original_kind(RangeUnitKind::Crawler, [500, 48, 500]),
        ];
        assert_eq!(units[0].body.mm, 200);
        let mut m = Matter::with_economy(&units, Some(&econ));
        for (slot, u) in units.iter_mut().enumerate() {
            let v = &u.body.vol;
            let cell = (0..usize::from(v.nz))
                .flat_map(|z| {
                    (0..usize::from(v.ny))
                        .flat_map(move |y| (0..usize::from(v.nx)).map(move |x| [x, y, z]))
                })
                .find(|[x, y, z]| v.get(*x, *y, *z))
                .unwrap();
            assert!(m.melt_unit(slot, u, 0, cell));
            assert!(u.body.remove(cell[0], cell[1], cell[2]));
            u.removed.push(cell.map(|x| x as u8));
        }
        assert!(m.economy.ledger.balanced());
        let spider = &m.debris.fragments[0];
        assert_eq!(m.economy.ledger.held(spider.held), 785);
        assert_eq!(spider.mass_g, 62800);
        struct Flat;
        impl voxel::Generator for Flat {
            fn material(&self, _x: u32, y: u32, _z: u32) -> u16 {
                u16::from(y < 48)
            }
        }
        let world = World::new(768, 256, 768, 100, Box::new(Flat));
        let roundtrip = |matter: &Matter| {
            let mut b = Blob::new();
            matter.save(&mut b);
            let mut out = Matter::with_economy(&units, Some(&econ));
            let mut scan = Scan::new(&b.v);
            out.load(&mut scan, &world, &units)?;
            let mut restored = Blob::new();
            out.save(&mut restored);
            assert!(b.v == restored.v && scan.ok() && scan.left() == 0);
            Some(())
        };
        roundtrip(&m).expect("mixed roster");
        for i in 0..2 {
            m.debris.fragments[i].mass_g += 1;
            assert!(roundtrip(&m).is_none());
            m.debris.fragments[i].mass_g -= 1;
        }
        m.debris.fragments[0].mass_g /= 8;
        assert!(
            roundtrip(&m).is_none(),
            "a 200 mm piece cannot shed seven eighths of its mass"
        );
    }
}
