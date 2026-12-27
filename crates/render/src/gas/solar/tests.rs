use super::*;
use std::sync::OnceLock;

// 1.6 m centres from the sixth tick after scenario_charge([6440,513,7960],
// 1000) with anni-cannon. Only 18 centres have lost their original ground.
const CUT: [[u16; 5]; 4] = [
    [29, 40, 33, 27, 0],
    [26, 39, 35, 34, 15],
    [19, 29, 30, 26, 14],
    [1, 21, 18, 14, 0],
];
fn survey() -> Arc<GroundSurvey> {
    static DATA: OnceLock<Arc<GroundSurvey>> = OnceLock::new();
    DATA.get_or_init(|| {
        let raw = include_bytes!("../../../../../data/asset-studio/world/range-ground.bin");
        Arc::new(GroundSurvey::decode(raw.as_slice().into()).unwrap())
    })
    .clone()
}
fn idx(x: usize, z: usize) -> usize {
    z / PITCH as usize * 625 + x / PITCH as usize
}

fn cut(light: &mut Relight, refill: bool) {
    for (j, row) in CUT.iter().enumerate() {
        for (i, &h) in row.iter().enumerate() {
            let index = idx(6408 + 16 * i, 7944 + 16 * j);
            light.change(index, if refill { 0 } else { h });
        }
    }
}

#[test]
fn collapse_opens_two_shadow_paths_and_refill_restores_the_original_rows() {
    let map = survey();
    assert_eq!(map.grid(), [625; 2]);
    let mut light = Relight::new(map.clone());
    let original = light.rows();
    assert!(light.pending.is_empty());
    cut(&mut light, false);
    let queued = light.pending.len();
    assert!(queued > 0 && queued < 2048);
    cut(&mut light, false);
    assert_eq!(light.pending.len(), queued);
    light.work(7);
    assert_eq!(light.pending.len(), queued - 7);
    while !light.pending.is_empty() {
        light.work(37);
    }
    let lit = light.rows();
    // Independent full-map bake with the same heights and exterior skyline.
    for (x, z, c, a, b) in [
        (6824, 7784, 0, 0, 255),
        (6792, 7800, 0, 0, 249),
        (6520, 7976, 0, 145, 156),
        (7048, 7288, 1, 17, 247),
        (7064, 7304, 1, 33, 240),
    ] {
        let i = idx(x, z);
        assert_eq!(original.lookup(i, c), a);
        assert!(lit.lookup(i, c).abs_diff(b) <= 1);
    }
    let mut totals = [0; 4];
    for (z, row) in lit.rows.iter().enumerate() {
        let Some(data) = row else {
            continue;
        };
        let base = (3 * 625 + z) * 625 * 4;
        for (p, &next) in data.iter().enumerate() {
            let was = map.pixels()[base + p];
            if was != next {
                assert!(next > was);
                totals[p % 4] += 1;
            }
        }
    }
    assert_eq!(totals, [34, 95, 0, 0]);
    assert_eq!(light.work(256), 0);
    assert!(Arc::ptr_eq(&lit, &light.rows()));
    // A cut on the receiver itself hands that cell back to local lighting.
    let receiver = idx(6824, 7784);
    light.change(receiver, 8);
    light.work(usize::MAX);
    assert_eq!(light.rows.lookup(receiver, 0), 0);
    assert_eq!(lit.lookup(receiver, 0), 255);
    light.change(receiver, 0);
    light.work(usize::MAX);
    assert_eq!(light.rows.lookup(receiver, 0), 255);
    cut(&mut light, true);
    light.work(usize::MAX);
    assert!(light.rows.rows.iter().all(Option::is_none));
    assert_eq!(lit.lookup(receiver, 0), 255);
}

#[test]
fn skipped_frames_rebind_and_explicit_clear_reconstruct_the_texture() {
    let map = survey();
    let mut light = Relight::new(map.clone());
    let stride = 625 * 4;
    let original = &map.pixels()[3 * 625 * stride..4 * 625 * stride];
    let mut texture = original.to_vec();
    let mut installed = None;
    cut(&mut light, false);
    light.work(300);
    let mut apply = |data: Option<&Arc<SunRows>>, texture: &mut [u8]| {
        let mut writes = 0;
        upload(Some(&map), &mut installed, data, |width, row, bytes| {
            let p = row as usize * stride;
            assert_eq!(width, 625);
            texture[p..p + stride].copy_from_slice(bytes);
            writes += 1;
        });
        writes
    };
    assert!(apply(Some(&light.rows), &mut texture) > 0);
    // Miss several extractions while the solve continues.
    while !light.pending.is_empty() {
        light.work(11);
    }
    let full = light.rows();
    assert!(apply(Some(&full), &mut texture) > 0);
    assert_eq!(apply(Some(&full), &mut texture), 0);
    let expected = texture.clone();
    assert_eq!(expected[idx(6824, 7784) * 4], 255);
    assert_eq!(apply(None, &mut texture), 26);
    assert_eq!(texture, original);
    assert_eq!(apply(Some(&full), &mut texture), 26);
    assert_eq!(texture, expected);
    cut(&mut light, true);
    light.work(usize::MAX);
    assert_eq!(apply(Some(&light.rows), &mut texture), 26);
    assert_eq!(texture, original);
    // A replaced atlas can share the dimensions and terrain key. It
    // must not inherit rows derived from another set of lighting planes.
    let other = Arc::new(GroundSurvey::from_runtime_planes(
        vec![0; 625 * 625 * 4 * crate::ground_survey::LAYERS as usize],
        map.key,
        map.size,
        map.suns,
    ));
    assert!(!Relight::supports(&other));
    upload(Some(&other), &mut installed, Some(&full), |_, _, _| {
        panic!("wrong survey")
    });
    assert!(installed.is_none());
}

#[test]
fn partial_queue_cancellation_and_unrecognized_shadows_are_conservative() {
    let map = survey();
    let mut light = Relight::new(map.clone());
    cut(&mut light, false);
    light.work(241);
    cut(&mut light, true);
    light.work(usize::MAX);
    assert!(light.rows.rows.iter().all(Option::is_none));
    cut(&mut light, false);
    let i = idx(6824, 7784);
    assert_eq!(light.surface.release(&map, &light.beams[0], i, 100), 100);
    assert_eq!(light.surface.release(&map, &light.beams[0], i, 0), 255);
}

#[test]
fn reverse_cone_matches_exhaustive_both_at_the_border_and_after_overlapping_cuts() {
    let map = survey();
    let mut light = Relight::new(map.clone());
    for (i, &(x, z)) in [
        (0, 624),
        (2, 618),
        (8, 610),
        (0, 596),
        (19, 602),
        (13, 601),
        (8, 610),
        (37, 612),
    ]
    .iter()
    .enumerate()
    {
        light.change(z * 625 + x, if i == 6 { 0 } else { 60 });
        light.work(13);
    }
    light.work(usize::MAX);
    // Touch the x=0 and z=624 boundaries, in two overlapping batches.
    for &(z0, loss) in &[(572, 75), (592, 88), (596, 64), (618, 34)] {
        for z in z0..=(z0 + 8).min(624) {
            for x in 0..5 {
                light.change(z * 625 + x, loss);
            }
        }
        light.work(45);
    }
    light.work(usize::MAX);
    let mut count = 0;
    let mut brute = Heights::new(&map);
    brute.loss.copy_from_slice(&light.surface.loss);
    for z in 545..625 {
        for x in 0..96 {
            let i = z * 625 + x;
            for c in 0..2 {
                let old = map.pixels()[4 * (3 * 625 * 625 + i) + c];
                let expected = brute.release(&map, &light.beams[c], i, old);
                if expected != old {
                    count += 1;
                }
                assert_eq!(light.rows.lookup(i, c), expected, "{x} {z} channel {c}");
            }
        }
    }
    assert!(count > 0);
}
