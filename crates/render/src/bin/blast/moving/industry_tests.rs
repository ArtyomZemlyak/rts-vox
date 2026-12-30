use super::*;
#[test]
fn industry_conversion_stops_on_missing_transfer() {
    let spec = modding::range_frontier::Fabricator {
        grid_power: 100,
        flux_per_second: 10 * sim_core::TICKS_PER_SECOND as u64,
        energy_per_mass: 1,
    };
    let events = [IndustryWork {
        tick: 4,
        station: 2,
        edge: None,
        amount: 5,
    }];
    assert_eq!(conversion_load(&events, 2, 4, spec), 0.5);
    assert_eq!(conversion_load(&events, 2, 5, spec), 0.);
    assert_eq!(conversion_load(&events, 1, 4, spec), 0.);
    assert_eq!(conversion_load(&[cut(4, 1)], 9, 4, spec), 0.);
}

#[test]
fn industry_receipts_reject_duplicates_future_and_old_generations() {
    let mut e = IndustryWork {
        tick: 8,
        station: 1,
        edge: Some([1, 2, 3]),
        amount: 1,
    };
    assert!(fresh(Some((1, 7)), 1, 10, &e));
    assert!(!fresh(Some((1, 8)), 1, 10, &e));
    assert!(!fresh(Some((1, 7)), 2, 10, &e));
    assert!(!fresh(Some((1, 7)), 1, 7, &e));
    assert!(!fresh(Some((1, 7)), 1, 16, &e));
    e.amount = 0;
    assert!(!fresh(None, 1, 8, &e));
}

fn cut(tick: u32, x: i32) -> IndustryWork {
    IndustryWork {
        tick,
        station: 9,
        edge: Some([x, 3, 8]),
        amount: 1,
    }
}

fn point(edge: [i32; 3]) -> Option<Vec3> {
    Some(Vec3::from_array(edge.map(|v| v as f32)))
}

#[test]
fn industry_patch_joins_only_consecutive_local_receipts_of_one_station() {
    let mut events = [cut(4, 10), cut(5, 12), cut(6, 16)];
    let [a, b] = patch(&events, 9, 6, point).unwrap();
    assert_eq!(a.x, 11.);
    assert!((b.x - 38. / 3.).abs() < 0.001);
    assert!(patch(&events, 9, 7, point).is_none());
    assert!(patch(&events, 9, 6, |e| if e[0] == 12 { None } else { point(e) }).is_none());
    events[1].station = 8;
    assert!(patch(&events, 9, 6, point).is_none());
    events[1] = cut(5, 120);
    assert!(patch(&events, 9, 6, point).is_none());
    events[0] = cut(4, 120);
    events[1] = cut(5, 15);
    let [a, b] = patch(&events, 9, 6, point).unwrap();
    assert_eq!((a.x, b.x), (15., 15.5));
    events[2].amount = 0;
    assert!(patch(&events, 9, 6, point).is_none());
}

#[test]
fn industry_patch_preserves_the_previous_endpoint_as_the_window_rolls() {
    let events = std::array::from_fn::<_, 8, _>(|n| cut(n as u32, 20 + n as i32));
    for tick in 2..=7 {
        assert_eq!(
            patch(&events, 9, tick - 1, point).unwrap()[1],
            patch(&events, 9, tick, point).unwrap()[0]
        );
    }
}

#[test]
fn industry_press_uses_only_paid_front_progress() {
    let product = Some(RangeUnitKind::Crawler);
    assert_eq!(feed(product, None), 0.);
    assert_eq!(feed(None, Some((5, 10, 100, 100))), 0.);
    assert_eq!(feed(product, Some((5, 10, 0, 100))), 0.);
    assert_eq!(feed(product, Some((5, 10, 25, 100))), 0.25);
    assert_eq!(
        feed(Some(RangeUnitKind::SkobaDrone), Some((5, 10, 100, 100))),
        0.5
    );
    assert_eq!(feed(product, Some((5, 0, 100, 100))), 0.);
}

#[test]
fn industry_vanes_close_at_zero_and_cycle_in_opposition() {
    assert_eq!(stroke(0., 20, 0.5), 0.);
    assert_eq!(stroke(0., 60, 1.), 0.);
    assert!(stroke(1., 20, 0.) > stroke(1., 60, 0.));
    assert!(stroke(1., 20, 1.) < stroke(1., 60, 1.));
    assert!(stroke(1., 20, 0.) < std::f32::consts::FRAC_PI_2);
    assert_eq!(stroke(1., 20, 0.) * 0.5, stroke(0.5, 20, 0.));
}

#[test]
fn industry_socket_tracks_each_surviving_greben_roof_independently() {
    let mut u = RangeUnit::original_kind(RangeUnitKind::GrebenStorage, [500, 16, 500]);
    let first = socket(&u, 20).unwrap();
    let second = socket(&u, 60).unwrap();
    assert_eq!(second - first, Vec3::Z * 80.);
    assert_eq!(first.y, 208.);
    assert!(u.body.remove(116, 103, 20));
    assert!(socket(&u, 20).is_none());
    assert_eq!(socket(&u, 60), Some(second));
    assert!(u.body.remove(94, 103, 51));
    assert!(socket(&u, 60).is_none());
}

#[test]
fn industry_stroke_stops_at_an_intervening_void_or_cliff() {
    let span = [Vec3::new(1., 18., 1.), Vec3::new(7., 18., 1.)];
    assert!(continuous_floor(span, |_, _| 18));
    assert!(!continuous_floor(span, |x, _| if x == 4 { 0 } else { 18 }));
    assert!(!continuous_floor(span, |x, _| if x == 4 { 31 } else { 18 }));
}

#[test]
fn industry_socket_resolves_a_coarse_roof_in_world_units() {
    let mut u = RangeUnit::original_kind(RangeUnitKind::GrebenStorage, [500, 16, 500]);
    // Only exercise the local interface, without rebuilding an entire map.
    u.body = voxel::unit::UnitBody::new_scaled(88, 52, 40, 4, 400);
    for [x, z] in [[58, 10], [47, 5], [47, 14], [69, 5], [69, 14]] {
        u.body.set(x, 51, z, voxel::unit::Part::Armour);
    }
    assert_eq!(socket(&u, 20), Some(Vec3::new(58., 208., -38.)));
    assert!(socket(&u, 60).is_none());
}
