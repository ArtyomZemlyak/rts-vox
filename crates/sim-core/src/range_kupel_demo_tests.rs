use super::BlastRange;
use modding::{explosion::ExplosionConfig, range::RangeLayout};

fn demo() -> BlastRange {
    let layout =
        RangeLayout::from_ron(include_str!("../../../data/asset-studio/kupel/demo.ron")).unwrap();
    let config = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut r = BlastRange::with_layout(config, layout).unwrap();
    r.start_free_control().unwrap();
    r.set_physics_workers(1);
    r.set_navigation_workers(1);
    r
}

// Shave the topmost armour only. A larger cut on the walker also breaks
// a segment mount, so check the surviving and severed cases separately.
fn remove_roof(r: &mut BlastRange, id: usize, count: usize) {
    let u = &mut r.units[id];
    let (a, b, c) = (
        u.body.vol.nx as usize,
        u.body.vol.ny as usize,
        u.body.vol.nz as usize,
    );
    let mut pts = vec![];
    for x in 0..a {
        for z in 0..c {
            let Some(y) = (0..b).rev().find(|&y| u.body.vol.get(x, y, z)) else {
                continue;
            };
            if u.body.part_at(x, y, z) == voxel::unit::Part::Armour {
                let d = x.abs_diff(a * 3 / 4).pow(2) + z.abs_diff(c / 3).pow(2);
                pts.push((d, x, y, z));
            }
        }
    }
    pts.sort_unstable();
    for &(_, x, y, z) in pts.iter().take(count) {
        assert!(u.body.remove(x, y, z));
        u.removed.push([x as u8, y as u8, z as u8]);
    }
    assert_eq!(u.removed.len(), count);
    r.matter.annihilate_body(id, count);
    u.refresh_damage(id);
}

fn stock(r: &BlastRange) -> u64 {
    r.side_store(true).unwrap().0 + r.tank_held(4).unwrap()
}

fn material(r: &BlastRange) -> u64 {
    stock(r)
        + (0..r.units.len())
            .map(|i| r.matter.economy.ledger.held(r.matter.body_container(i)))
            .sum::<u64>()
}

#[test]
fn kupel_demo_pays_exactly_for_four_parallel_repairs_and_resumes_mid_cast() {
    let mut r = demo();
    let initial = stock(&r);
    // Full-width damage on the T1 roof also disconnects a mount. Here we
    // want four connected bodies eligible in the very first tick.
    #[cfg(not(feature = "foundry"))]
    let counts = [76, 5, 490, 490];
    #[cfg(feature = "foundry")]
    let counts = [4, 3, 7, 9];
    let mut cost = 0;
    for (i, &n) in counts.iter().enumerate() {
        remove_roof(&mut r, i + 1, n);
        cost += r.matter.body_quantum(i + 1, 0) * n as u64;
    }
    let balance = material(&r);
    assert_eq!(r.kupel_targets(0).len(), 4);
    r.step();
    #[cfg(feature = "foundry")]
    {
        // Strider's 34,744 quantum exceeds one legacy tick (502,400 / 20 = 25,120),
        // so its first legal coarse cell lands on tick 2 without free speed.
        assert_eq!(r.units[1].removed.len(), counts[0]);
        r.step();
    }
    #[cfg(not(feature = "foundry"))]
    let first_tick = 1usize;
    #[cfg(feature = "foundry")]
    let first_tick = 2usize;
    for (i, &n) in counts.iter().enumerate() {
        let id = i + 1;
        let u = &r.units[id];
        assert!(
            u.removed.len() < n,
            "unit {id} did not repair on tick {first_tick}: removed={}/{n}, min_q={}, stock={}",
            u.removed.len(),
            r.matter.body_min_quantum(id),
            stock(&r),
        );
    }
    let mut copy = BlastRange::restore(r.config, &r.snapshot()).unwrap();
    copy.set_physics_workers(1);
    copy.set_navigation_workers(1);
    for _ in 0..48 {
        r.step();
        copy.step();
    }
    assert_eq!(r.state_hash(), copy.state_hash());
    assert!(r
        .units
        .iter()
        .all(|u| u.removed.is_empty() && u.seg_removed.is_empty()));
    assert_eq!(material(&r), balance);
    assert_eq!(stock(&r), initial - cost);
}

#[test]
fn kupel_reclaims_loose_matter_once_and_never_reprints_a_lost_segment() {
    let mut r = demo();
    #[cfg(not(feature = "foundry"))]
    remove_roof(&mut r, 1, 490);
    #[cfg(feature = "foundry")]
    {
        remove_roof(&mut r, 1, 4);
        let config = r.config;
        let u = &mut r.units[1];
        let leg = u.body.legs[0];
        let seg = usize::from(leg.thigh);
        let y = usize::try_from((leg.hip.1 + leg.knee.1) / 2).unwrap();
        let vol = &u.body.segments[seg].body.vol;
        let (nx, nz) = (usize::from(vol.nx), usize::from(vol.nz));
        let (root_before, seg_before) = (u.removed.len(), u.seg_removed.len());
        let mut cut = 0;
        for x in 0..nx {
            for z in 0..nz {
                if u.body.segments[seg].body.vol.get(x, y, z) {
                    u.receive_seg_cell(seg, [x, y, z], u32::MAX, &config);
                    cut += 1;
                }
            }
        }
        assert!(cut > 0);
        assert_eq!(u.seg_removed.len() - seg_before, cut);
        r.matter.annihilate_removed(1, u, root_before, seg_before);
        u.refresh_damage(1);
    }
    let balance = material(&r);
    for _ in 0..160 {
        r.step();
    }
    let walker = &r.units[1];
    assert!(
        walker.removed.is_empty(),
        "walker root still damaged after 160 ticks: removed={}, min_q={}, stock={}",
        walker.removed.len(),
        r.matter.body_min_quantum(1),
        stock(&r),
    );
    assert!(!walker.seg_removed.is_empty());
    assert!(walker
        .seg_removed
        .iter()
        .all(|(i, _)| walker.seg_gone[*i as usize]));
    assert!(r.kupel_targets(0).is_empty());
    assert_eq!(material(&r), balance);
}

#[test]
fn unpowered_work_conserves_coarse_and_non_divisible_rates() {
    let hz = crate::TICKS_PER_SECOND as u64;
    assert_eq!(super::unpowered_work(0, 34_744, 0), 0);
    assert_eq!(super::unpowered_work(502_400, 0, 0), 0);

    // Strider coarse cell (34,744) at legacy 502,400/s: tick 0 yields 0, tick 1 yields 1 cell.
    assert_eq!(super::unpowered_work(502_400, 34_744, 0), 0);
    assert_eq!(super::unpowered_work(502_400, 34_744, 1), 34_744);

    // Fine cells (rate >= hz * density) keep identical per_second_rate budgets, divisible or not.
    for &(rate, density) in &[(502_400u64, 1_000u64), (200, 10), (201, 10)] {
        let mut sum = 0u64;
        for t in 0..hz as u32 {
            let w = super::unpowered_work(rate, density, t);
            assert_eq!(w, super::per_second_rate(rate, t));
            sum += w;
        }
        assert_eq!(sum, rate);
    }

    // Coarse cells conserve exact cumulative work across ticks, including rates
    // not divisible by Hz and the density == floor(rate / hz) + 1 boundary where
    // per_second_rate alternates between density - 1 and density.
    for &(rate, density, ticks) in &[
        (502_400u64, 34_744u64, 1_000u32),
        (502_407, 34_744, 1_000),
        (502_410, 502_410 / hz + 1, 1_000),
        (37, 10, (hz * 10) as u32),
        (181, 10, (hz * 10) as u32),
        (185, 10, (hz * 10) as u32),
        (195, 10, (hz * 10) as u32),
        (199, 10, (hz * 10) as u32),
    ] {
        let denom = u128::from(hz) * u128::from(density);
        let mut total = 0u64;
        for t in 0..ticks {
            let w = super::unpowered_work(rate, density, t);
            assert_eq!(w % density, 0);
            assert!(w <= density);
            total += w;
            let expected = (u128::from(t + 1) * u128::from(rate) / denom) as u64 * density;
            assert_eq!(total, expected, "rate={rate}, density={density}, tick={t}");
        }
        if u64::from(ticks) == hz * density {
            assert_eq!(total, rate * density);
        }
    }

    // High tick values stay overflow-free in u128.
    let high = super::unpowered_work(502_400, 34_744, u32::MAX);
    assert!(high == 0 || high == 34_744);
}
