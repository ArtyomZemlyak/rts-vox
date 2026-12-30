//! Independent point queries check procedural column runs and precedence.
use super::*;
use modding::range::{RangeBlock, RangeCanyonRamp, RangeRidge, RangeRoad, RangeUnitDef, RangeZone};
use std::collections::BTreeSet;

#[test]
fn uniform_subsoil_proof_respects_interior_blocks_surfaces_and_foundations() {
    for level in [16, 80, 272] {
        let mut l = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron"))
            .unwrap()
            .with_ground_level(level)
            .unwrap();
        l.battle = true;
        l.blocks.clear();
        l.units.clear();
        let min = [110, 1, 110];
        let max = [520, (level - 1) as u32, 520];
        let g = RangeTerrain::new(true, Some(l.clone()));
        assert_eq!(g.uniform_box(min, max), Some(1));
        for z in (min[2]..max[2]).step_by(31) {
            for x in (min[0]..max[0]).step_by(29) {
                for y in [min[1], max[1] - 1] {
                    assert_eq!(g.material(x, y, z), 1);
                }
            }
        }
        assert_eq!(g.uniform_box(min, [520, level as u32, 520]), None);
        for mat in [0, 2, 65535] {
            l.blocks = vec![RangeBlock {
                min: [300, 2, 300],
                max: [310, 4, 310],
                material: mat,
            }];
            let g = RangeTerrain::new(true, Some(l.clone()));
            assert_eq!(g.uniform_box(min, max), None, "interior tile mat={mat}");
            assert_eq!(g.uniform_box([110, 1, 110], [120, 4, 120]), Some(1));
            assert_eq!(g.material(301, 3, 301), mat);
        }
        l.blocks.clear();
        l.units = vec![RangeUnitDef {
            kind: RangeUnitKind::TurretT1,
            at: [350, level, 330],
            allied: true,
            weapon: None,
        }];
        let g = RangeTerrain::new(true, Some(l));
        assert_eq!(
            g.uniform_box(
                [345, (level - 2) as u32, 325],
                [355, (level - 1) as u32, 335]
            ),
            None
        );
    }
}

fn compare(gen: &RangeTerrain, points: &BTreeSet<(u32, u32)>) {
    for &(x, z) in points {
        let candidates = gen
            .material_candidates(
                [x.saturating_sub(31), 0, z.saturating_sub(31)],
                [x + 33, 300, z + 33],
            )
            .unwrap();
        for (y0, len) in [
            (0, 192),
            (0, 0),
            (0, 1),
            (1, 14),
            (14, 2),
            (15, 1),
            (16, 16),
            (31, 2),
            (60, 16),
            (191, 9),
            (192, 16),
        ] {
            let mut out = vec![65534; len];
            gen.column(x, z, y0, &mut out);
            for (i, &material) in out.iter().enumerate() {
                assert!(
                    candidates.contains(&material),
                    "missing material{material} at {x},{},{z}",
                    y0 + i as u32
                );
                assert_eq!(
                    material,
                    gen.material(x, y0 + i as u32, z),
                    "{x},{z}, y0={y0}, len={len}, i={i}"
                );
            }
        }
    }
}

fn add_box(points: &mut BTreeSet<(u32, u32)>, lo: [i32; 3], hi: [i32; 3], size: [u32; 3]) {
    for x in [
        lo[0] - 1,
        lo[0],
        lo[0] + 1,
        (lo[0] + hi[0]) / 2,
        hi[0] - 1,
        hi[0],
        hi[0] + 1,
    ] {
        for z in [
            lo[2] - 1,
            lo[2],
            lo[2] + 1,
            (lo[2] + hi[2]) / 2,
            hi[2] - 1,
            hi[2],
            hi[2] + 1,
        ] {
            if x >= 0 && z >= 0 && x < size[0] as i32 && z < size[2] as i32 {
                points.insert((x as u32, z as u32));
            }
        }
    }
}

#[test]
fn column_runs_match_points_across_every_stock_scenario() {
    let base = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
    for id in 0..modding::range_skirmish::STOCK.len() {
        let layout = modding::range_skirmish::stock(id)
            .unwrap()
            .apply_to(base.clone())
            .unwrap();
        let mut points = BTreeSet::new();
        let gen = RangeTerrain::new(true, Some(layout.clone()));
        for unit in &layout.units {
            add_box(&mut points, unit.at, unit.at, layout.size);
        }
        for b in layout.blocks.iter().chain(gen.index.foundations.iter()) {
            add_box(&mut points, b.min, b.max, layout.size);
        }
        for zone in &layout.zones {
            add_box(
                &mut points,
                [zone.min[0], 0, zone.min[1]],
                [zone.max[0], 192, zone.max[1]],
                layout.size,
            );
        }
        if let Some(course) = &layout.course {
            add_box(
                &mut points,
                [course.min[0], 0, course.min[1]],
                [course.max[0], 192, course.max[1]],
                layout.size,
            );
            for ramp in &course.ramps {
                add_box(&mut points, ramp.min, ramp.max, layout.size);
            }
        }
        for mound in &layout.mounds {
            add_box(&mut points, mound.min, mound.max, layout.size);
        }
        compare(&gen, &points);
        assert!(points.len() > 100, "scenario{id} did not exercise geometry");
    }
}

#[test]
fn column_runs_keep_air_cut_material_ids_and_foundation_priority() {
    let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    layout.battle = true;
    layout.units = vec![RangeUnitDef {
        kind: RangeUnitKind::TurretT1,
        at: [350, 16, 330],
        allied: true,
        weapon: None,
    }];
    layout.zones = vec![RangeZone {
        name: "test".into(),
        scenario: None,
        min: [300, 280],
        max: [390, 370],
        spawn: [350, 16, 330],
        target: [380, 16, 330],
        level: None,
    }];
    layout.roads = vec![RangeRoad {
        width: 12,
        points: vec![[310, 320], [385, 320]],
    }];
    layout.blocks = vec![
        RangeBlock {
            min: [330, 0, 300],
            max: [375, 64, 350],
            material: 300,
        },
        RangeBlock {
            min: [340, 8, 310],
            max: [365, 50, 340],
            material: 0,
        },
        RangeBlock {
            min: [345, 20, 320],
            max: [370, 40, 345],
            material: 2,
        },
        RangeBlock {
            min: [350, 31, 325],
            max: [371, 67, 346],
            material: 65535,
        },
    ];
    for course in [true, false] {
        for level in [None, Some(8), Some(40)] {
            let mut layout = layout.clone();
            layout.zones[0].level = level;
            if !course {
                layout.course = None;
            }
            let gen = RangeTerrain::new(true, Some(layout.clone()));
            let mut points = BTreeSet::new();
            for z in (275..375).step_by(3) {
                for x in (295..395).step_by(3) {
                    points.insert((x, z));
                }
            }
            for b in layout.blocks.iter().chain(gen.index.foundations.iter()) {
                add_box(&mut points, b.min, b.max, layout.size);
            }
            compare(&gen, &points);
            assert_eq!(gen.material(350, 15, 330), foundation::tuning().material);
            assert_eq!(gen.material(341, 19, 311), 0);
            assert_eq!(gen.material(350, 31, 330), 65535);
        }
    }
}

#[test]
fn column_runs_preserve_first_match_with_maximum_overlapping_blocks() {
    let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    layout.blocks = (0..modding::range::MAX_RANGE_BLOCKS)
        .map(|i| RangeBlock {
            min: [380, if i % 2 == 0 { 0 } else { 8 }, 430],
            max: [420, if i % 2 == 0 { 8 } else { 192 }, 470],
            material: (i % 7) as u16,
        })
        .collect();
    let gen = RangeTerrain::new(true, Some(layout));
    // The front two half-columns hide every older block. Both a full
    // column and slices crossing their boundary retain exact precedence.
    compare(&gen, &BTreeSet::from([(400, 450)]));
    let mut out = [65534; 192];
    gen.column(400, 450, 0, &mut out);
    assert!(out[..8]
        .iter()
        .all(|&m| m == ((modding::range::MAX_RANGE_BLOCKS - 2) % 7) as u16));
    assert!(out[8..]
        .iter()
        .all(|&m| m == ((modding::range::MAX_RANGE_BLOCKS - 1) % 7) as u16));
}

#[test]
fn deep_range_columns_match_scalar_materials_and_preserve_authored_scene() {
    let old = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    let raised = old.clone().with_ground_level(80).unwrap();
    assert_eq!(raised.clone().with_ground_level(80).unwrap(), raised);
    assert_eq!(raised.clone().with_ground_level(16).unwrap(), old);
    let low = RangeTerrain::new(true, Some(old));
    let high = RangeTerrain::new(true, Some(raised));
    for (x, z) in [
        (40, 40),
        (359, 312),
        (399, 336),
        (410, 450),
        (520, 510),
        (300, 560),
    ] {
        let mut col = [0u16; 256];
        high.column(x, z, 0, &mut col);
        for y in 0..256 {
            assert_eq!(
                col[y as usize],
                high.material(x, y, z),
                "column {x} {y} {z}"
            );
            if y < 64 {
                assert_eq!(col[y as usize], 1);
            } else {
                assert_eq!(
                    col[y as usize],
                    low.material(x, y - 64, z),
                    "translation {x} {y} {z}"
                );
            }
        }
    }
}

fn road_contains_reference(x: u32, z: u32, a: [i32; 2], b: [i32; 2], radius: i128) -> bool {
    let dx = (b[0] - a[0]) as i128;
    let dz = (b[1] - a[1]) as i128;
    let px = x as i128 - a[0] as i128;
    let pz = z as i128 - a[1] as i128;
    let len2 = dx * dx + dz * dz;
    let dot = (px * dx + pz * dz).clamp(0, len2);
    let ox = px * len2 - dx * dot;
    let oz = pz * len2 - dz * dot;
    ox * ox + oz * oz <= radius * radius * len2 * len2
}

#[test]
fn road_membership_matches_projection_at_endpoints_verges_and_degenerate_segments() {
    let mut rng = fx::rng::Rng::new(393, 809);
    for (a, b) in [
        ([100, 100], [100, 100]),
        ([10, 10], [200, 10]),
        ([200, 10], [10, 10]),
        ([0, 0], [0, 200]),
        ([-30, -70], [400, 280]),
        ([32000, 16000], [-32000, -16000]),
    ] {
        for radius in [-10i128, 0, 1, 3, 10, 100] {
            for x in 0..256 {
                for z in 0..256 {
                    assert_eq!(
                        road_contains(x, z, a, b, radius),
                        road_contains_reference(x, z, a, b, radius),
                        "x={x} z={z} a={a:?} b={b:?} radius={radius}"
                    );
                }
            }
        }
    }
    for _ in 0..100000 {
        let a = [
            rng.below(65536) as i32 - 32768,
            rng.below(65536) as i32 - 32768,
        ];
        let b = [
            rng.below(65536) as i32 - 32768,
            rng.below(65536) as i32 - 32768,
        ];
        let x = rng.below(65536);
        let z = rng.below(65536);
        let radius = i128::from(rng.below(1000));
        assert_eq!(
            road_contains(x, z, a, b, radius),
            road_contains_reference(x, z, a, b, radius)
        );
    }
}

#[test]
#[ignore = "manual exact road membership timing, run alone in release"]
fn measure_road_membership() {
    use std::{hint::black_box, time::Instant};
    let layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
    let mut inputs = Vec::new();
    for road in &layout.roads {
        for pair in road.points.windows(2) {
            let x0 = pair[0][0].min(pair[1][0]);
            let z0 = pair[0][1].min(pair[1][1]);
            let width = pair[0][0].abs_diff(pair[1][0]) + 129;
            let depth = pair[0][1].abs_diff(pair[1][1]) + 129;
            for i in 0..8192 {
                inputs.push((
                    (x0 - 64 + (i * 73 % width) as i32).max(0) as u32,
                    (z0 - 64 + (i * 131 % depth) as i32).max(0) as u32,
                    pair[0],
                    pair[1],
                    i128::from(road.width / 2),
                ));
            }
        }
    }
    assert!(!inputs.is_empty());
    let mut times = [Vec::new(), Vec::new()];
    for repeat in 0..13 {
        for optimized in if repeat % 2 == 0 {
            [false, true]
        } else {
            [true, false]
        } {
            let start = Instant::now();
            let mut count = 0;
            for &(x, z, a, b, r) in black_box(&inputs) {
                count += usize::from(if optimized {
                    road_contains(x, z, a, b, r)
                } else {
                    road_contains_reference(x, z, a, b, r)
                });
            }
            black_box(count);
            times[usize::from(optimized)].push(start.elapsed().as_nanos());
            println!("ROAD_SAMPLE optimized={optimized} count={count}");
        }
    }
    for (optimized, ns) in times.iter_mut().enumerate() {
        ns.sort_unstable();
        println!(
            "ROAD optimized={optimized} n={} median_ns={} min_ns={} max_ns={}",
            inputs.len(),
            ns[6],
            ns[0],
            ns[12]
        );
    }
}

#[test]
fn authored_soil_prefix_matches_points_on_road_shoulder_relief_and_air() {
    let mut map = modding::map_studio::plain(512, 80).unwrap();
    map.authored_surface = true;
    map.scattered_forest = true;
    map.roads.push(RangeRoad { width: 16, points: vec![[80, 160], [440, 160]] });
    map.blocks.push(RangeBlock { min: [390, 90, 260], max: [400, 98, 268], material: 0 });
    let f = map.heightfield.as_mut().unwrap();
    f.interpolated = true;
    f.heights.fill(112);
    f.materials.fill(10);
    f.relief = vec![modding::range::ReliefPatch::new(
        [159, 301], [3, 3], 4, vec![0, 0, 0, 0, -41, 0, 0, 0, 0],
    ).unwrap()];
    let size = map.size;
    let terrain = RangeTerrain::new(true, Some(map)).with_tree_cache(size);
    for (x, z) in [(161, 160), (161, 198), (161, 251), (163, 305), (0, 0), (511, 511)] {
        for y0 in [0, 66, 71, 79, 80, 111, 112, 150] {
            for len in [1, 7, 127] {
                let mut out = vec![65535; len];
                let n = terrain.authored_soil_prefix(terrain.index.at(x, z), x, z, y0, &mut out)
                    .expect("unlayered column");
                for (i, &m) in out.iter().enumerate() {
                    let expected = terrain.material(x, y0 + i as u32, z);
                    assert_eq!(if i < n { m } else { 0 }, expected, "{x},{z} y0={y0} i={i}");
                }
            }
        }
    }
    let mut out = [0; 128];
    assert!(terrain.authored_soil_prefix(terrain.index.at(391, 265), 391, 265, 0, &mut out).is_none());
    terrain.column(391, 265, 0, &mut out);
    assert_eq!([out[89], out[90], out[97], out[98]], [1, 0, 0, 1]);
}

#[test]
fn heightfield_columns_match_point_material_for_raise_lower_and_paint() {
    let mut layout = modding::map_studio::plain(512, 80).unwrap();
    let field = layout.heightfield.as_mut().unwrap();
    let low = field.index(160, 160).unwrap();
    field.heights[low] = 48;
    field.materials[low] = 10;
    let high = field.index(416, 416).unwrap();
    field.heights[high] = 112;
    field.materials[high] = 6;
    let gen = RangeTerrain::new(true, Some(layout));
    assert_eq!(gen.column_of(160, 160).ground, 48);
    assert_eq!(gen.material(160, 47, 160), 10);
    assert_eq!(gen.material(160, 48, 160), 0);
    assert_eq!(gen.column_of(416, 416).ground, 112);
    assert_eq!(gen.material(416, 111, 416), 6);
    assert_eq!(gen.material(416, 112, 416), 0);
    compare(&gen, &BTreeSet::from([(160, 160), (416, 416), (256, 256)]));
}


#[test]
fn ridge_columns_match_point_material_and_expose_rock() {
    let mut layout = modding::map_studio::plain(4096, 256).unwrap();
    layout.heightfield = None;
    layout.size[1] = 1024;
    layout.ridges = vec![RangeRidge {
        points: vec![[600, 1600, 640], [1300, 1800, 920], [2000, 1500, 760]],
        width: 420,
        seed: 91,
    }];
    layout.validate().unwrap();
    let gen = RangeTerrain::new(false, Some(layout.clone()));
    let crest = layout.ridges[0].height(1300, 1800, 256).unwrap();
    assert!(crest > 256 && crest <= 920);
    assert_eq!(gen.material(1300, 300, 1800), 6);
    assert_eq!(gen.material(1300, (crest + 16) as u32, 1800), 0);
    assert_eq!(layout.ridges[0].height(300, 300, 256), None);
    let candidates = gen
        .material_candidates([1200, 0, 1700], [1400, 1024, 1900])
        .unwrap();
    assert!(candidates.contains(&6));
    for x in (400..=2200).step_by(128) {
        for z in (1100..=2200).step_by(128) {
            let mut column = vec![65534; 1024];
            gen.column(x, z, 0, &mut column);
            for (y, &material) in column.iter().enumerate() {
                assert_eq!(material, gen.material(x, y as u32, z), "{x},{z},{y}");
            }
        }
    }
}


#[test]
fn raised_canyon_ramp_extends_the_fast_column_ceiling() {
    let mut layout = modding::map_studio::plain(4096, 256).unwrap();
    layout.heightfield = None;
    layout.size[1] = 1024;
    layout.canyon_ramps = vec![RangeCanyonRamp {
        points: vec![[1000, 1000, 128, 256], [1000, 1200, 128, 320]],
    }];
    layout.validate().unwrap();
    let gen = RangeTerrain::new(false, Some(layout));
    let mut column = vec![65534; 400];
    gen.column(1000, 1100, 0, &mut column);
    for y in 0..400 {
        assert_eq!(column[y], gen.material(1000, y as u32, 1100), "y={y}");
    }
    assert_eq!(column[286], 6);
    assert_eq!(column[287], 8);
    assert_eq!(column[288], 0);
}

#[test]
fn signed_relief_cuts_solid_chunks_and_agrees_with_columns() {
    use modding::range::ReliefPatch;
    let mut layout = modding::map_studio::plain(512, 80).unwrap();
    let f = layout.heightfield.as_mut().unwrap();
    f.interpolated = true;
    let n = f.index(163, 165).unwrap();
    f.materials[n] = 6;
    let mut offsets = vec![0; 5 * 3];
    offsets[6..9].copy_from_slice(&[-41, -11, 33]);
    f.relief = vec![ReliefPatch::new([159, 161], [5, 3], 4, offsets).unwrap()];
    layout.validate().unwrap();
    let soil = layout.subsoil_material;
    let gen = RangeTerrain::new(true, Some(layout));
    assert_eq!(gen.uniform_chunk([160, 32, 160], [192, 64, 192]), None);
    assert_eq!(gen.uniform_chunk([160, 0, 160], [192, 32, 192]), Some(soil));
    assert_eq!(
        gen.uniform_chunk([192, 32, 160], [224, 64, 192]),
        Some(soil)
    );
    assert_eq!(gen.column_of(163, 165).ground, 39);
    assert_eq!(gen.material(163, 38, 165), 6);
    assert_eq!(gen.material(163, 39, 165), 0);
    assert_eq!(gen.column_of(171, 165).ground, 113);
    assert_eq!(gen.material(171, 112, 165), 6);
    let points = (158..=176)
        .flat_map(|x| (160..=170).map(move |z| (x, z)))
        .collect();
    compare(&gen, &points);
}

#[test]
fn signed_relief_window_matches_cell_centres_and_validates_edges() {
    let mut scene = modding::map_studio::plain(512, 80).unwrap();
    let f = scene.heightfield.as_mut().unwrap();
    f.interpolated = true;
    let mut offsets = vec![0; 11 * 3];
    offsets[12..21].copy_from_slice(&[-41, -11, 33, 18, 19, 3, 10, 0, 7]);
    f.relief = vec![modding::range::ReliefPatch::new([164, 164], [11, 3], 4, offsets).unwrap()];
    let coarse = RangeTerrain::survey_layout(scene.clone());
    let patch = RangeTerrain::survey_window(scene.clone(), [156, 162], [49, 14]).unwrap();
    assert_eq!(patch.len(), 49 * 14);
    for (k, h) in [39, 99, 87].into_iter().enumerate() {
        let col = patch[6 * 49 + 12 + k * 16];
        assert_eq!(col[0], h);
        let [h, mat, water, flags] = col;
        assert_eq!([h, mat, water, flags & 3], coarse[10 * 32 + 10 + k]);
    }
    for (xy, wh) in [
        ([512, 1], [1, 1]),
        ([1, 511], [1, 2]),
        ([0, 0], [0, 2]),
        ([u32::MAX, 0], [1, 1]),
        ([0, 0], [u32::MAX, u32::MAX]),
    ] {
        assert!(RangeTerrain::survey_window(scene.clone(), xy, wh).is_err());
    }
    assert_eq!(
        RangeTerrain::survey_window(scene, [511, 511], [1, 1])
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn survey_window_marks_one_root_per_admitted_habitat_tile() {
    let mut scene = modding::map_studio::plain(1024, 80).unwrap();
    scene.clear_min = [0; 2];
    scene.clear_max = [200; 2];
    scene.forest_regions = Some(vec![modding::range::RangeForest {
        min: [560, 560],
        max: [616, 588],
        density: 100,
        fade_at_edge: false,
        habitat: "f0".into(),
        tree_height: Some([64, 64]),
    }]);
    let terrain = RangeTerrain::new(true, Some(scene.clone()));
    let (_, _, x, z) = terrain.tree_cell(20, 20).unwrap();
    let patch = RangeTerrain::survey_window(scene.clone(), [560; 2], [56, 28]).unwrap();
    assert_eq!(patch.iter().filter(|c| c[3] & 1 != 0).count(), 28 * 28);
    assert_eq!(patch.iter().filter(|c| c[3] & 4 != 0).count(), 1);
    assert_eq!(patch[((z - 560) * 56 + x - 560) as usize][3] & 5, 5);
    assert!(RangeTerrain::survey_layout(scene).iter().all(|c| c[3] < 4));
}

#[test]
fn scattered_forest_crown_crosses_habitat_cells_without_losing_voxels_or_roots() {
    let mut scene = modding::map_studio::plain(1024, 80).unwrap();
    scene.clear_min = [0; 2];
    scene.clear_max = [200; 2];
    scene.forest_regions = Some(vec![modding::range::RangeForest {
        min: [420, 466],
        max: [989, 979],
        density: 100,
        fade_at_edge: false,
        habitat: String::new(),
        tree_height: Some([64, 64]),
    }]);
    let legacy = scene.clone();
    scene.scattered_forest = true;
    assert_eq!(
        RangeTerrain::changed_areas(&legacy, &scene),
        vec![([0, 0], [1024, 1024])]
    );
    let cold = RangeTerrain::new(true, Some(scene.clone()));
    let cached = RangeTerrain::new(true, Some(scene.clone())).with_tree_cache(scene.size);
    let mut crossings = 0;
    let mut roots = vec![];
    for j in 14..36 {
        for i in 14..36 {
            let Some((base, tall, x, z)) = cold.tree_cell(i, j) else { continue };
            roots.push((x,z));
            assert_eq!(cold.material(x,base,z),5);
            // At dy=10 a 64 dm pine has a full 9 dm crown. Test every
            // quadrant, including cells with a different tree of their own.
            for (sx,sz) in [(0,8),(-8,0),(8,0),(0,-8),(6,6),(-6,6),(-6,-6),(6,-6)] {
                let (u,v) = ((x as i32+sx) as u32,(z as i32+sz) as u32);
                if (u/28,v/28) == (i,j) { continue; }
                crossings += 1;
                let owner = Some((base, tall, x, z));
                assert_eq!(cached.tree_for_column(u, v), owner);
                assert_eq!(cold.tree_for_column(u, v), owner);
                let a = [u,base+10,v];
                assert_eq!(cold.material(u,a[1],v),4);
                assert_eq!(cached.material(u,a[1],v),4);
                let mut column = [0; 72];
                let mut other = [0; 72];
                cached.column(u,v,base,&mut column);
                cold.column(u,v,base,&mut other);
                assert_eq!(column,other);
                assert_eq!(column[10],4);
                assert!(cached.material_candidates(a,a.map(|q|q+1)).unwrap().contains(&4));
            }
        }
    }
    assert!(crossings > 100);
    let patch = RangeTerrain::survey_window(scene, [392; 2], [632; 2]).unwrap();
    assert_eq!(patch.iter().filter(|c| c[3] & 4 != 0).count(),roots.len());
    for (x,z) in roots {
        assert_eq!(patch[((z-392)*632+x-392) as usize][3] & 5,5);
    }
}

#[test]
fn geological_strata_columns_match_point_voxels_across_canyons_peaks_and_courses() {
    let mut scene =
        RangeLayout::from_ron(include_str!("../../../data/range-quarries.ron")).unwrap();
    scene.strata = Some(modding::range::RangeStrata::stock_for_seed(0x517A_2026));
    let gen = RangeTerrain::new(true, Some(scene.clone()));
    assert_eq!(gen.uniform_box([120, 4, 120], [180, 32, 180]), None);
    let mut pts = BTreeSet::new();
    for (x, z) in [
        (1200, 1500),
        (4500, 5000),
        (5030, 5000),
        (3700, 5000),
        (1600, 3700),
        (2200, 4050),
        (1900, 7500),
        (8800, 8500),
    ] {
        pts.insert((x, z));
    }
    for gx in (500..9500).step_by(900) {
        for gz in (500..9500).step_by(900) {
            pts.insert((gx, gz));
        }
    }
    compare(&gen, &pts);
    let mut seen = BTreeSet::new();
    for &(x, z) in &pts {
        let mut col = [0u16; 256];
        gen.column(x, z, 0, &mut col);
        for (y, &m) in col.iter().enumerate() {
            assert_eq!(m, gen.material(x, y as u32, z), "strata mismatch at {x},{y},{z}");
            seen.insert(m);
        }
    }
    for stratum in modding::range::strata::STRATA_MATERIALS {
        assert!(seen.contains(&stratum), "missing stratum {stratum}");
    }
}

#[test]
fn ore_lenses_column_runs_and_points_keep_real_overlays_and_expose_the_substrate() {
    let mut layout = modding::map_studio::plain(512,48).unwrap();
    layout.authored_surface = true;
    layout.blocks = vec![
        RangeBlock { min: [70,18,82], max: [112,58,108], material: 3 },
        RangeBlock { min: [70,18,82], max: [112,58,108], material: 17 },
        RangeBlock { min: [85,23,93], max: [109,45,105], material: 19 },
        RangeBlock { min: [87,32,94], max: [92,53,98], material: 0 },
    ];
    let mut shaped = layout.clone();
    shaped.ore_lenses = Some(modding::range::OreLenses::new(39));
    assert!(!RangeTerrain::changed_areas(&layout, &shaped).is_empty());
    let mut dense = shaped.clone();
    dense.ore_lenses = Some(shaped.ore_lenses.unwrap().retaining(70).unwrap());
    assert!(!RangeTerrain::changed_areas(&shaped, &dense).is_empty());
    let gen = RangeTerrain::new(true, Some(shaped.clone()));
    let mut seen = [false; 20];
    for z in 82..108 {
        for x in 70..112 {
            let c = gen.column_of(x, z);
            let mut data = [u16::MAX; 40];
            gen.column(x, z, 18, &mut data);
            for (index,&m) in data.iter().enumerate() {
                let y = 18+index as u32;
                let expected = shaped.blocks.iter().rev().find_map(|b| {
                    let (lo,hi,mat) = shaped.block_span(b,x as i32,z as i32)?;
                    (lo..hi).contains(&(y as i32)).then_some(mat)
                }).unwrap();
                assert_eq!(m,expected);
                assert_eq!(gen.at(&c,x,y,z),expected);
                assert_eq!(gen.material(x,y,z),expected);
                seen[expected as usize] = true;
            }
        }
    }
    assert!(seen[0] && seen[3] && seen[17] && seen[19]);
}

#[test]
fn ore_lenses_snapshot_keeps_edited_voxel_and_collision() {
    let mut map = modding::map_studio::plain(512,48).unwrap();
    map.authored_surface = true;
    map.ore_lenses = Some(modding::range::OreLenses::new(39));
    map.blocks.push(RangeBlock { min: [70,34,82], max: [112,48,108], material: 18 });
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut sim = BlastRange::with_layout(cfg,map).unwrap();
    assert!(sim.world.solid(91,47,95));
    assert_eq!(sim.world.material(91,47,95),18);
    sim.world.queue_edit(voxel::Edit::dig_if(91,47,95,18));
    sim.world.flush();
    assert!(!sim.world.solid(91,47,95));
    assert_eq!(sim.world.material(91,47,95),0);
    let restored = BlastRange::restore(sim.config,&sim.snapshot()).unwrap();
    assert_eq!(restored.state_hash(),sim.state_hash());
    assert_eq!(restored.layout.as_ref().unwrap().ore_lenses,Some(modding::range::OreLenses::new(39)));
    assert_eq!(restored.world.material(91,47,95),0);
    assert!(!restored.world.solid(91,47,95));
    assert_eq!(restored.world.material(91,46,95),18);
}

#[test]
fn massif_preserves_tree_sites_and_reseats_trunks_in_cached_columns() {
    let mut layout = modding::map_studio::plain(1024, 80).unwrap();
    layout.scattered_forest = true;
    layout.forest_regions = Some(vec![modding::range::RangeForest {
        min: [500, 500], max: [892, 892], density: 100, fade_at_edge: false,
        habitat: String::new(), tree_height: Some([45, 60]),
    }]);
    layout.mounds.push(modding::range::RangeMound {
        min: [504, 80, 540], max: [846, 188, 786],
    });
    layout.rock_mounds = vec![0];
    layout.rockbed = Some(modding::range::Rockbed::new(41));
    let old = RangeTerrain::survey_trees(layout.clone());
    layout.rockbed.as_mut().unwrap().massifs = true;
    let new = RangeTerrain::survey_trees(layout.clone());
    let cache = RangeTerrain::new(true, Some(layout.clone())).with_tree_cache(layout.size);
    assert_eq!(old.len(), new.len());
    let mut changed = 0;
    for ([a, h, b, n], [x, y, z, count]) in old.into_iter().zip(new) {
        assert_eq!((x,z,count), (a,b,n));
        changed += usize::from(h != y);
        assert_eq!(cache.column_of(x, z).soil_height(), y);
        assert_ne!(cache.material(x, y-1, z), 0);
        assert_eq!(cache.material(x, y, z), 5);
    }
    assert!(changed > 5);
}

#[test]
fn massif_invalidates_soil_mounds_without_a_rock_material_list() {
    let mut layout = modding::map_studio::plain(512,48).unwrap();
    layout.mounds.push(modding::range::RangeMound { min: [70,48,80], max: [211,135,183] });
    layout.rock_mounds.clear();
    let mut next = layout.clone();
    next.rockbed = Some(modding::range::Rockbed {seed: 7, massifs: true});
    assert!(!RangeTerrain::changed_areas(&layout,&next).is_empty());
    assert!(!RangeTerrain::changed_areas(&next,&layout).is_empty());
}

#[test]
fn rockbed_ore_lenses_survive_edits_resets_and_replay() {
    use modding::range::{OreLenses, RangeMound, Rockbed};
    let mut layout = modding::map_studio::plain(512,48).unwrap();
    layout.authored_surface = true;
    layout.mounds.push(RangeMound { min: [70,48,80], max: [211,135,183] });
    layout.rock_mounds = vec![0];
    layout.blocks.push(RangeBlock { min: [119,30,108], max: [161,48,154], material: 18 });
    let config = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let validator = placement::Validator::default();
    let mut sim = BlastRange::with_layout(config, layout.clone()).unwrap();
    let legacy = sim.state_hash();
    let mut previous = layout.clone();
    for (bed,ore,massifs) in [
        (Some(4101),Some(39101),false),
        (Some(4101),Some(39101),true),
        (Some(0),Some(39101),false),
        (None,Some(39101),false),
        (None,None,false),
    ] {
        layout.rockbed = bed.map(|seed| Rockbed {seed, massifs});
        layout.ore_lenses = ore.map(OreLenses::new);
        if bed == Some(0) {
            layout.ore_lenses = Some(layout.ore_lenses.unwrap().retaining(70).unwrap());
        }
        assert!(!RangeTerrain::changed_areas(&previous,&layout).is_empty());
        sim = sim.rebuilt_with_layout(config,layout.clone(),&validator).unwrap();
        let fresh = BlastRange::with_layout(config,layout.clone()).unwrap();
        assert_eq!(sim.state_hash(),fresh.state_hash());
        if bed.is_none() && ore.is_none() {
            assert_eq!(sim.state_hash(),legacy);
        }
        let gen = RangeTerrain::new(true,Some(layout.clone()));
        for z in (85..183).step_by(7) {
            for x in (72..211).step_by(9) {
                let c = gen.column_of(x,z);
                let y = layout.mound_height(0,x as i32,z as i32).unwrap() as u32;
                assert_eq!(c.soil_height(),y);
                let mut run = [0;112];
                gen.column(x,z,29,&mut run);
                for k in [47,y-1,y] {
                    let value = gen.material(x,k,z);
                    assert_eq!(value,gen.at(&c,x,k,z));
                    assert_eq!(value,run[(k-29) as usize]);
                    assert_eq!(value,sim.world.material(x,k,z));
                    assert_eq!(sim.world.solid(x,k,z),k<y);
                }
                if y>48 { assert_eq!(sim.world.material(x,y-1,z),6); }
            }
        }
        assert_eq!(sim.world.material(140,47,131),18);
        sim.world.queue_edit(voxel::Edit::dig_if(140,47,131,18));
        sim.world.flush();
        let snap = sim.snapshot();
        let text = sim.layout.as_ref().unwrap().to_ron().unwrap();
        assert_eq!(text.contains("massifs"), massifs);
        assert!(snap.windows(text.len()).any(|bytes| bytes == text.as_bytes()));
        let restored = BlastRange::restore(sim.config,&snap).unwrap();
        assert_eq!(restored.state_hash(),sim.state_hash());
        assert_eq!(restored.layout.as_ref().unwrap().rockbed, layout.rockbed);
        assert!(!restored.world.solid(140,47,131));
        assert_eq!(restored.world.material(140,47,131),0);
        previous = layout.clone();
    }
}

#[test]
fn ore_lenses_strike_cap_respects_paint_order_and_point_queries() {
    use modding::range::{OreLenses, OreStrike};
    let mut map = modding::map_studio::plain(512, 48).unwrap();
    map.authored_surface = true;
    let mut ore = OreLenses::new(39101).retaining(70).unwrap();
    map.blocks = vec![
        RangeBlock { min: [64,20,64], max: [224,48,224], material: 3 },
        RangeBlock { min: [64,20,64], max: [224,48,224], material: 18 },
        RangeBlock { min: [65,46,151], max: [68,48,163], material: 0 },
    ];
    map.ore_lenses = Some(ore);
    let before = map.clone();
    ore.strike = Some(OreStrike::X);
    map.ore_lenses = Some(ore);
    assert!(!RangeTerrain::changed_areas(&before,&map).is_empty());
    let gen = RangeTerrain::new(true, Some(map));
    let mut seen = BTreeSet::new();
    for x in 64..74 {
        for z in 80..210 {
            let c = gen.column_of(x,z);
            let mut out = [u16::MAX; 28];
            gen.column(x,z,20,&mut out);
            for (k,&mat) in out.iter().enumerate() {
                seen.insert(mat);
                let y = k as u32 + 20;
                assert_eq!(mat,gen.material(x,y,z));
                assert_eq!(mat,gen.at(&c,x,y,z));
            }
            if x == 64 && z == 153 {
                assert_eq!(out[0],3);
                assert!(out[1..26].iter().all(|&mat| mat==18));
                assert_eq!(&out[26..], &[6,6]);
            }
            if x == 65 && z == 153 {
                assert_eq!(&out[26..], &[0,0]);
            }
        }
    }
    assert_eq!(seen, BTreeSet::from([0,3,6,18]));
}

#[test]
fn ore_lenses_strike_snapshot_preserves_the_opened_stone_cap() {
    use modding::range::{OreLenses, OreStrike};
    let mut map = modding::map_studio::plain(512, 48).unwrap();
    map.authored_surface = true;
    let mut ore = OreLenses::new(39101).retaining(70).unwrap();
    ore.strike = Some(OreStrike::X);
    map.ore_lenses = Some(ore);
    map.blocks.push(RangeBlock { min: [64,20,64], max: [224,48,224], material: 18 });
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut sim = BlastRange::with_layout(cfg,map).unwrap();
    for y in [47,46] {
        assert_eq!(sim.world.material(64,y,153),6);
        sim.world.queue_edit(voxel::Edit::dig_if(64,y,153,6));
    }
    sim.world.flush();
    let restored = BlastRange::restore(sim.config,&sim.snapshot()).unwrap();
    assert_eq!(restored.state_hash(),sim.state_hash());
    assert_eq!(restored.layout.as_ref().unwrap().ore_lenses,Some(ore));
    assert!(!restored.world.solid(64,46,153));
    assert_eq!(restored.world.material(64,45,153),18);
    assert!(restored.world.solid(64,45,153));
}
