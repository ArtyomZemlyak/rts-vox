use super::{placement, Generator, RangeLayout, RangeTerrain, RangeUnitKind};

fn layout() -> RangeLayout {
    RangeLayout::from_ron(include_str!("../../../data/range-basalt-rift.ron"))
        .expect("valid Basalt Rift layout")
}

#[test]
fn basalt_rift_starts_and_crossings() {
    let layout = layout();
    assert_eq!([layout.size[0], layout.size[2]], [10_000, 10_000]);
    assert!(layout.battle);
    assert_eq!(
        RangeLayout::from_ron(&layout.to_ron().unwrap()).unwrap(),
        layout
    );

    let (allies, enemies) = layout.units.split_at(layout.units.len() / 2);
    assert_eq!(allies[0].kind, RangeUnitKind::Base);
    for (ally, enemy) in allies.iter().zip(enemies) {
        assert!(ally.allied && !enemy.allied);
        assert_eq!(ally.kind, enemy.kind);
        assert_eq!(
            enemy.at,
            [10_000 - ally.at[0], ally.at[1], 10_000 - ally.at[2]]
        );
    }

    let terrain = placement::Validator
        .prepare(&layout)
        .expect("all starting machines fit the pristine terrain");
    let floor = layout.ground_level as u32;
    for road in &layout.roads {
        for pair in road.points.windows(2) {
            let [x, z] = pair[0];
            let dx = pair[1][0] - x;
            let dz = pair[1][1] - z;
            let intervals = dx.abs().max(dz.abs()).div_euclid(10).max(1);
            for step in 0..=intervals {
                let center = [x + step * dx / intervals, z + step * dz / intervals];
                // Sample a four-metre clearance corridor, including the decks.
                for offset in [-20, 0, 20] {
                    let [x, z] = if dx.abs() >= dz.abs() {
                        [center[0], center[1] + offset]
                    } else {
                        [center[0] + offset, center[1]]
                    };
                    let mut column = [0; 31];
                    terrain.column(x as u32, z as u32, floor - 1, &mut column);
                    assert_ne!(column[0], 0, "missing road floor at {x},{z}");
                    assert!(
                        column[1..].iter().all(|&m| m == 0),
                        "blocked road at {x},{z}"
                    );
                }
            }
        }
    }
    for (x, z, deck) in [(4500, 2500, 3), (5035, 4955, 2), (5500, 7500, 3)] {
        assert_eq!(terrain.material(x, floor - 1, z), deck);
        assert_eq!(terrain.material(x, floor - 8, z), 0);
    }
    for (x, z) in [(3940, 4410), (6059, 5589)] {
        assert_eq!(terrain.material(x, 134, z), 2, "factory roof");
        assert_eq!(terrain.material(x, 135, z), 0, "sky above the factory");
        assert_eq!(terrain.material(x, 85, z), 0, "hollow factory interior");
    }
}

#[test]
fn basalt_rift_groves_are_optional_and_keep_column_queries_consistent() {
    let layout = layout();
    let mut bare = layout.clone();
    bare.forest_regions = Some(vec![]);
    let bare_terrain = RangeTerrain::new(true, Some(bare.clone()));
    assert!((43..63).all(|x| (64..84).all(|z| bare_terrain.tree_cell(x, z).is_none())));
    assert!(!RangeTerrain::changed_areas(&layout, &bare).is_empty());

    let mut legacy = bare;
    legacy.forest_regions = None;
    assert!(!legacy.to_ron().unwrap().contains("forest_regions"));
    let stock = RangeTerrain::new(true, Some(legacy));
    assert!((43..63).any(|x| (64..84).any(|z| stock.tree_cell(x, z).is_some())));

    let mut invalid = layout.clone();
    invalid.forest_regions.as_mut().unwrap()[0].max[0] = 0;
    assert!(invalid.validate().is_err());
    let terrain = RangeTerrain::new(true, Some(layout.clone())).with_tree_cache(layout.size);
    let trunks = (43..63).flat_map(|x| (64..84).map(move |z| (x, z)));
    let mut trees = 0;
    for (x, z) in trunks {
        if let Some((base, height, tx, tz)) = terrain.tree_cell(x, z) {
            let mut column = [0; 36];
            terrain.column(tx, tz, base, &mut column);
            assert_eq!(column[0], 5);
            for y in 0..height {
                assert_eq!(column[y as usize], terrain.material(tx, base + y, tz));
            }
            trees += 1;
        }
    }
    assert!(trees > 100 && trees < 400);
}
