use super::{Crossing, Route};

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
