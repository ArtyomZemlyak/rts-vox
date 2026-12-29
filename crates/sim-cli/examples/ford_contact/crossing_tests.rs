use super::{column_liquid, support::Evidence, Crossing, Route};

#[test]
fn ford_raw_centre_band_is_not_lifted_when_a_reference_is_embedded() {
    let wet = |y| {
        column_liquid(
            y,
            128,
            |h| h < 76,
            |h| match h {
                76 => 240,
                77 => 120,
                78 => 60,
                _ => 0,
            },
        )
    };
    // The original upper bound is still y + 2. It must not reach 78 at y=75.
    assert_eq!(wet(75), 0);
    assert_eq!(wet(76), 420);
    assert_eq!(wet(77), 420);
    assert_eq!(wet(74), 0);
    // Detached spray one cell above a dry bed cannot lift the reference.
    assert_eq!(
        column_liquid(75, 128, |h| h < 76, |h| u32::from(h == 77)),
        0
    );
}

#[test]
fn ford_walker_cannot_see_water_through_a_one_voxel_deck() {
    for y in [75, 76, 77] {
        let under = |h| u32::from(h == 74);
        assert_eq!(column_liquid(y, 128, |h| h == 75, under), 0);
    }
    // Even when the top face is wet, count none of the water underneath.
    let both = |h| match h {
        74 => 4096,
        76 => 5,
        _ => 0,
    };
    assert_eq!(column_liquid(76, 128, |h| h == 75, both), 5);
    // An embedded reference sees no liquid on either side.
    assert_eq!(column_liquid(75, 128, |h| h == 75 || h == 78, both), 0);
}

#[test]
fn ford_one_dm_crouch_after_the_middle_still_requires_real_water_on_exit() {
    // Sampled Z and walking reference over a 76 dm bed on a shallow reach.
    let proof = |wet_exit| {
        let mut check = Crossing::new(79, 114);
        for (tick, z, y) in [
            (36, 805, 76),
            (37, 809, 76),
            (38, 813, 76),
            (39, 817, 76),
            (40, 821, 75),
            (41, 825, 75),
        ] {
            let liquid = column_liquid(
                y,
                128,
                |h| h < 76,
                |h| u32::from((wet_exit || tick < 40) && (76..78).contains(&h)),
            );
            let support = Evidence {
                walking: true,
                grounded: true,
                bed_y: 76,
                sole_wet: 1,
                units_per_voxel: 4096,
                bed_liquid: if wet_exit || tick < 40 { 4096 } else { 0 },
                axis_liquid: 4096,
                ..Default::default()
            };
            let _ = check.observe(
                tick,
                Some((z - 720, 0)),
                -4..4,
                support.wet(y, liquid),
                Vec::new,
            );
        }
        check.proof()
    };
    assert_eq!(proof(true), Some((36, 39, 41)));
    assert_eq!(proof(false), None);
}

#[test]
fn ford_line_interpolates_large_coordinates_both_ways() {
    for args in [
        "--from 80000 70000 --to 10000 30000",
        "--from 10000 30000 --to 80000 70000",
    ] {
        let route = Route::parse(
            [90000, 128, 90000],
            args.split_whitespace().map(str::to_owned),
        )
        .unwrap();
        assert_eq!(route.on_line(route.from), Some(0));
        assert_eq!(route.on_line([45000, 50000]), Some(35000));
        assert_eq!(route.on_line([45000, 50001]), None);
        assert_eq!(route.on_line(route.to), Some(70000));
    }
}

fn passage(samples: impl IntoIterator<Item = (usize, i32, bool)>) -> Option<(u32, u32, u32)> {
    let mut check = Crossing::new(85, 115);
    let mut file = None;
    for (tick, (position, side, wet)) in samples.into_iter().enumerate() {
        let tick = tick as u32;
        if let Some(bytes) = check.observe(tick, Some((position, side)), -4..4, wet, || {
            tick.to_le_bytes().to_vec()
        }) {
            assert!(file.replace(bytes).is_none());
        }
    }
    if let Some(tick) = check.saved {
        assert_eq!(file.unwrap(), tick.to_le_bytes().to_vec());
    }
    check.proof()
}

#[test]
fn ford_stone_before_or_after_midpoint_retries_the_wet_checkpoint() {
    for (rock, mid) in [(99, 101), (101, 103)] {
        let rows = (0..130).map(|p| {
            let wet = p == 42 || ((85..115).contains(&p) && p != rock);
            (p, 0, wet)
        });
        assert_eq!(passage(rows), Some((85, mid, 114)));
    }
}

#[test]
fn ford_rejects_puddles_bridges_and_bypasses_even_with_a_wet_midpoint() {
    let puddle = (0..130).map(|p| (p, 0, (100..103).contains(&p)));
    assert_eq!(passage(puddle), None);
    let bypass = (0..130).map(|p| (p, 4, (85..115).contains(&p)));
    assert_eq!(passage(bypass), None);
    let bridge = (0..130).map(|p| (p, 0, p == 85 || p == 114 || (100..103).contains(&p)));
    assert_eq!(passage(bridge), None);
    let stalled = (0..130).flat_map(|p| {
        let wet = p == 85 || p == 114 || p == 100;
        std::iter::repeat_n((p, 0, wet), if p == 100 { 60 } else { 1 })
    });
    assert_eq!(passage(stalled), None);
}

#[test]
fn ford_accepts_skipped_coordinates_and_a_small_transverse_correction() {
    let rows = (0..130).step_by(3).map(|p| (p, -4, (85..115).contains(&p)));
    assert_eq!(passage(rows), Some((29, 34, 38)));
}

#[test]
fn ford_reports_all_wet_ticks_separately_from_channel_contacts() {
    let mut crossing = Crossing::new(85, 115);
    // Isolated pond before the ford. The last two seeded positions have
    // a lateral detour, then runoff continues beyond the requested span.
    for p in 0..130 {
        let wet = p == 42 || ((85..121).contains(&p) && p != 110);
        let side = if (113..115).contains(&p) { 4 } else { 0 };
        let _ = crossing.observe(p as u32, Some((p, side)), -4..4, wet, Vec::new);
    }
    assert_eq!(crossing.all_wet, Some((42, 120)));
    assert_eq!(crossing.wet_ticks, 36);
    assert_eq!(crossing.proof(), Some((85, 100, 112)));
}

#[test]
fn ford_does_not_prove_an_exit_from_runoff_only() {
    let mut crossing = Crossing::new(85, 115);
    for p in 0..130 {
        let wet = (85..105).contains(&p) || (115..121).contains(&p);
        let _ = crossing.observe(p as u32, Some((p, 0)), -4..4, wet, Vec::new);
    }
    assert_eq!(crossing.all_wet, Some((85, 120)));
    assert_eq!(crossing.wet_ticks, 26);
    assert_eq!(crossing.exit, None);
    assert_eq!(crossing.proof(), None);
}
