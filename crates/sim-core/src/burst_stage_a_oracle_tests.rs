use super::*;

#[test]
fn oracle_gather_column_spans_80_and_300_hulls_and_overflow_matches_dense_enumeration() {
    for hull_count in [80usize, 300usize] {
        let mut fragments = Vec::new();
        for i in 0..1537u32 {
            let turn = (i % 11) as i32 * 1999;
            let (c, s) = (angle::cos(turn), angle::sin(turn));
            // Cluster first 64 fragments around (32, 32) so >= 5 hulls overlap one span.
            let (px, pz) = if i < 64 {
                (
                    Fx::from_ratio(64 + (i % 8) as i32, 2),
                    Fx::from_ratio(64 + (i / 8) as i32, 2),
                )
            } else {
                (
                    Fx::from_ratio((i % 48) as i32 * 13 + 4, 2),
                    Fx::from_ratio((i / 48) as i32 * 11 + 4, 2),
                )
            };
            fragments.push(Fragment {
                id: u64::from(i) + 1,
                position: V3::new(px, Fx::from_int(15 + (i % 19) as i32), pz),
                velocity: V3::ZERO,
                material: 2,
                paint: None,
                mm: if i % 7 == 0 { 300 } else { 150 },
                basis: [
                    V3::new(c, Fx::ZERO, s),
                    V3::UP,
                    V3::new(s.neg(), Fx::ZERO, c),
                ],
                mass_g: 100,
                count: 5,
                shape: 0x1f,
                side: 2,
                chunk: None,
                held: i + 1,
                resting: true,
            });
        }

        let mut hulls: Vec<_> = (0..hull_count)
            .map(|i| {
                // First 8 hulls tightly overlap around (32, 32) to force `[OVERFLOW_SPAN_HULL, off]`.
                let (hx, hz) = if i < 8 {
                    (Fx::from_int(31 + (i % 3) as i32 * 2), Fx::from_int(31 + (i / 3) as i32 * 2))
                } else {
                    (
                        Fx::from_int(((i * 17) % 300) as i32 + 2),
                        Fx::from_int(((i * 29) % 180) as i32 + 2),
                    )
                };
                Hull {
                    pos: [hx, Fx::ZERO, hz],
                    head: (i as i32) * 2731,
                    half: [Fx::from_int(4), Fx::from_int(3)],
                    height: Fx::from_int(4),
                    vel: [Fx::ZERO; 3],
                    step: Fx::ONE,
                    solid: None,
                }
            })
            .collect();

        for workers in [1, 2, 4, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            let mut scratch = ColumnMergeScratch::default();
            for step in 0..6 {
                match step {
                    // Step 1: identical inputs -> hits row cache including overflow rows.
                    2 => {
                        // Mutate hull #75 (> 64!) and hull #250 (when 300) to verify Vec<u64> changed_hulls.
                        hulls[75].head += 4096;
                        if hull_count > 250 {
                            hulls[250].pos[0] = hulls[250].pos[0].add(Fx::from_int(3));
                        }
                    }
                    3 => {
                        // Mutate one of the clustered overflow hulls (#5).
                        hulls[5].pos[2] = hulls[5].pos[2].add(Fx::from_int(2));
                    }
                    4 => {
                        // Remove an overflow hull so overflow indices shift while count stays > 64.
                        hulls.pop();
                    }
                    5 => {
                        // Re-add a hull at a new spot.
                        hulls.push(Hull {
                            pos: [Fx::from_int(33), Fx::ZERO, Fx::from_int(33)],
                            head: 1234,
                            half: [Fx::from_int(5), Fx::from_int(4)],
                            height: Fx::from_int(4),
                            vel: [Fx::ZERO; 3],
                            step: Fx::ONE,
                            solid: None,
                        });
                    }
                    _ => {}
                }

                let reach: Vec<_> = hulls.iter().map(Hull::footprint_box).collect();
                let floor: Vec<_> = (0..fragments.len()).collect();
                let bounds: Vec<_> = fragments.iter().map(|f| Some(f.bounds())).collect();

                let mut expected = BTreeMap::<[i32; 2], u16>::new();
                for &i in &floor {
                    let f = &fragments[i];
                    let p = arr(f.position);
                    let (lo, hi) = bounds[i].unwrap();
                    let low = [0, 2].map(|a| ((p[a].add(lo[a]).raw() >> 32) as i32).max(0));
                    let high = [0, 2].map(|a| (p[a].add(hi[a]).raw() >> 32) as i32);
                    let top =
                        (-(p[1].add(hi[1]).neg().raw() >> 32)).clamp(0, i64::from(u16::MAX)) as u16;
                    for z in low[1]..=high[1] {
                        for x in low[0]..=high[0] {
                            if hulls
                                .iter()
                                .any(|h| !h.covers_point([p[0], p[2]]) && h.covers(x, z))
                            {
                                continue;
                            }
                            let slot = expected.entry([x, z]).or_insert(0);
                            *slot = (*slot).max(top);
                        }
                    }
                }

                let actual = pool
                    .install(|| {
                        gather_column_spans(
                            &fragments,
                            &bounds,
                            &floor,
                            &hulls,
                            &reach,
                            &mut scratch,
                            &|_, _| {},
                        )
                    })
                    .expect("dense >64 hull spans must use cached span path, never cliff");
                assert!(
                    !scratch.hull_overflow.is_empty(),
                    "clustered hulls must exercise OVERFLOW_SPAN_HULL side-table"
                );
                assert_eq!(
                    actual,
                    expected.into_iter().collect::<Vec<_>>(),
                    "hull_count={hull_count} workers={workers} step={step}"
                );
            }
        }
    }
}

#[test]
fn oracle_rotated_large_mm_floor_proof_and_retain_live_compaction_match_reference() {
    struct EmptyGen;
    impl voxel::Generator for EmptyGen {
        fn material(&self, _: u32, y: u32, _: u32) -> Mat {
            u16::from(y < 8)
        }
    }
    let mut w = voxel::World::new(256, 64, 256, 16384, Box::new(EmptyGen));
    let mut b = Bursts::default();

    // Place a single elevated pillar at (100, 14, 100) that will touch ONLY the outer
    // L1-inflated corner of a rotated `mm = 1000` (`scale = 10`) multi-cell stone!
    w.queue_edit(Edit::put(118, 14, 100, 2));
    w.flush();

    let turn = fx::angle::FULL / 8; // 45 degrees: maximizes L1 radius (~1.414 * 0.49 * 10 = 6.93 > 2!)
    let (c, s) = (angle::cos(turn), angle::sin(turn));
    let rotated_basis = [
        V3::new(c, Fx::ZERO, s),
        V3::UP,
        V3::new(s.neg(), Fx::ZERO, c),
    ];

    // Fragment 0: early sacrificial stone at index 0 to trigger `retain_live` shift compaction.
    b.fragments.push(Fragment {
        id: 1,
        position: V3::new(Fx::from_int(20), Fx::from_ratio(17, 2), Fx::from_int(20)),
        velocity: V3::ZERO,
        material: 2,
        paint: None,
        mm: 100,
        basis: IDENTITY,
        mass_g: 100,
        count: 1,
        shape: 1,
        side: 1,
        chunk: None,
        held: 1,
        resting: true,
    });

    // Fragment 1: rotated `mm = 1000` (`scale = 10`) 2-cell stone perched high in air,
    // supported ONLY at its L1-inflated rotated reach on pillar (118, 14, 100).
    b.fragments.push(Fragment {
        id: 2,
        position: V3::new(Fx::from_int(106), Fx::from_int(19), Fx::from_int(100)),
        velocity: V3::ZERO,
        material: 2,
        paint: None,
        mm: 1000,
        basis: rotated_basis,
        mass_g: 1000,
        count: 2,
        shape: 3, // two cells along local X
        side: 2,
        chunk: None,
        held: 2,
        resting: true,
    });

    // Add 1,100 rotated resting stones across the map so parallel classify + compaction run.
    for k in 0..1100u32 {
        let ang = (k as i32) * 1337;
        let (ck, sk) = (angle::cos(ang), angle::sin(ang));
        b.fragments.push(Fragment {
            id: u64::from(k) + 3,
            position: V3::new(
                Fx::from_int(16 + (k % 60) as i32 * 3),
                Fx::from_ratio(17, 2),
                Fx::from_int(16 + (k / 60) as i32 * 3),
            ),
            velocity: V3::ZERO,
            material: 2,
            paint: None,
            mm: 100,
            basis: [
                V3::new(ck, Fx::ZERO, sk),
                V3::UP,
                V3::new(sk.neg(), Fx::ZERO, ck),
            ],
            mass_g: 100,
            count: 2,
            shape: 3,
            side: 2,
            chunk: None,
            held: k + 3,
            resting: true,
        });
    }

    let mut scratch = RubbleScratch::default();
    let mut scratch_idx = RubbleScratch::default();
    let mut b_idx = Bursts::default();
    for f in &b.fragments {
        b_idx.fragments.push(Fragment {
            id: f.id,
            position: f.position,
            velocity: f.velocity,
            material: f.material,
            paint: f.paint,
            mm: f.mm,
            basis: f.basis,
            mass_g: f.mass_g,
            count: f.count,
            shape: f.shape,
            side: f.side,
            chunk: None,
            held: f.held,
            resting: f.resting,
        });
    }
    b_idx.sync_settled_index(4);

    let cold = nav::vehicle::Changed::everywhere();
    let r0 = b.rubble_with_scratch_changed(&w, &[], &[], &mut scratch, &|_, _| {}, Some(&cold));
    let r0_idx = b_idx.rubble_with_scratch_incremental(
        &w,
        &[],
        &[],
        &mut scratch_idx,
        &|_, _| {},
        Some(&cold),
        None,
    );
    assert_eq!(r0, b.rubble(&w, &[], &[]));
    assert_eq!(r0_idx, r0);
    assert!(
        scratch_idx.bounds.is_empty(),
        "synced index path must skip 24.9 MB bounds resize"
    );
    assert_eq!(scratch_idx.slot_proofs.len(), b_idx.index.entries.len());
    assert_eq!(
        scratch.prev_proofs.len(),
        b.fragments.len(),
        "rotated stones must populate RubbleFloorProof"
    );

    // Delete fragment 0 via `retain_live` (shifting all 1,101 downstream fragments by -1!).
    let removed = BTreeSet::from([1u32]);
    b_idx
        .index
        .compact_by_held(&b_idx.fragments, &removed, true, None);
    retain_live(&mut b_idx.fragments, &removed, |f| f.held, true);
    retain_live(&mut b.fragments, &removed, |f| f.held, true);
    let quiet = nav::vehicle::Changed::default();
    let r1 = b.rubble_with_scratch_changed(&w, &[], &[], &mut scratch, &|_, _| {}, Some(&quiet));
    let r1_idx = b_idx.rubble_with_scratch_incremental(
        &w,
        &[],
        &[],
        &mut scratch_idx,
        &|_, _| {},
        Some(&quiet),
        Some(r0_idx.sources()),
    );
    assert_eq!(
        r1,
        b.rubble(&w, &[], &[]),
        "shifted floor proofs must remain exact after retain_live"
    );
    assert_eq!(r1_idx, r1, "settled_slot floor proofs must stay exact across compaction");
    assert_eq!(r1_idx.sources(), r1.sources());
    assert_eq!(scratch.prev_proofs.len(), b.fragments.len());

    // Now dig the supporting pillar at (118, 14, 100) and mark ONLY column (118, 100) dirty:
    // without the widened `ceil(max_radius) + 2` margin, `mm = 1000` rotated proof would miss!
    w.queue_edit(Edit::dig(118, 14, 100));
    w.flush();
    let mut dirty = nav::vehicle::Changed::default();
    dirty.column(118, 100);
    let r2 = b.rubble_with_scratch_changed(&w, &[], &[], &mut scratch, &|_, _| {}, Some(&dirty));
    let r2_idx = b_idx.rubble_with_scratch_incremental(
        &w,
        &[],
        &[],
        &mut scratch_idx,
        &|_, _| {},
        Some(&dirty),
        Some(r1_idx.sources()),
    );
    assert_eq!(
        r2,
        b.rubble(&w, &[], &[]),
        "rotated mm=1000 L1 contact cell edit must invalidate RubbleFloorProof"
    );
    assert_eq!(
        r2_idx, r2,
        "rotated mm=1000 L1 contact cell edit must invalidate SlotFloorProof"
    );
    assert_eq!(r2_idx.sources(), r2.sources());
}

#[test]
fn oracle_parallel_keep_on_map_and_fx_retain_live_and_over_128_hull_substeps() {
    // 1. Parallel `keep_fragments_on_map` vs serial reference across caps & workers.
    let make_fragments = || -> Vec<Fragment> {
        (0..1300u32)
            .map(|i| Fragment {
                id: u64::from(i) + 1,
                position: V3::new(
                    Fx::from_int((i as i32 % 160) - 20),
                    Fx::from_int((i as i32 % 30) - 5),
                    Fx::from_int((i as i32 * 3 % 160) - 15),
                ),
                velocity: if i % 5 == 0 { V3::UP } else { V3::ZERO },
                material: 1,
                paint: None,
                mm: 100,
                basis: IDENTITY,
                mass_g: 100,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held: i + 1,
                resting: i % 3 != 0,
            })
            .collect()
    };
    for cap in [0usize, 1, 255, 256, 257, 512, 700, usize::MAX] {
        let mut serial = make_fragments();
        let (mut exp_fly, mut exp_park, mut exp_end) = (0usize, 0usize, 0usize);
        for (i, f) in serial.iter_mut().enumerate() {
            exp_fly += usize::from(!f.resting);
            if exp_park < cap && f.parkable() {
                exp_park += 1;
                exp_end = i + 1;
            }
            f.keep_on_map([128, 128]);
        }
        let exp_pool = FragmentPools {
            working: serial.len() - exp_park,
            parked: exp_park,
            flying: exp_fly,
        };
        for workers in [1, 4, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            let mut par = make_fragments();
            let (got_pool, got_end) =
                pool.install(|| keep_fragments_on_map(&mut par, [128, 128], cap));
            assert_eq!((got_pool, got_end), (exp_pool, exp_end), "cap={cap} workers={workers}");
            for (a, b) in par.iter().zip(&serial) {
                assert_eq!(a.position, b.position);
            }
        }
    }

    // 2. `retain_live` with > 262,144 ID span (FxLookup path) vs BTreeSet reference.
    let mut actual: Vec<u32> = (0..2048u32).map(|i| i * 500).collect();
    let mut expected = actual.clone();
    let removed: BTreeSet<u32> = (0..64u32).map(|i| i * 15_000).collect();
    assert!(*removed.last().unwrap() - *removed.first().unwrap() > 262_144);
    retain_live(&mut actual, &removed, |&v| v, true);
    expected.retain(|v| !removed.contains(v));
    assert_eq!(actual, expected);

    // 3. Flying fragment starting inside hull #160 (> 128) does not self-collide in `substeps`.
    struct FlatFloor;
    impl voxel::Generator for FlatFloor {
        fn material(&self, _: u32, y: u32, _: u32) -> Mat {
            u16::from(y < 8)
        }
    }
    let w = voxel::World::new(256, 64, 256, 4096, Box::new(FlatFloor));
    let tuning = crate::Tuning::from_ron(include_str!("../../../data/sim.ron")).unwrap();
    let motion = FragmentMotion::new(&tuning.blast);
    let non_evict_voxels = |_: [i32; 3]| true;
    struct OpenWalkerVoxels<F>(F);
    impl<F: Fn([i32; 3]) -> bool + Sync> Voxels for OpenWalkerVoxels<F> {
        fn solid(&self, p: [i32; 3]) -> bool {
            (self.0)(p)
        }
        fn evicts_under(&self) -> bool {
            false
        }
    }
    let vox = OpenWalkerVoxels(non_evict_voxels);
    let mut hulls: Vec<Hull<'_>> = (0..180)
        .map(|i| Hull {
            pos: [Fx::from_int(10 + (i % 15) as i32 * 14), Fx::from_int(8), Fx::from_int(10 + (i / 15) as i32 * 14)],
            head: 0,
            half: [Fx::from_int(3), Fx::from_int(3)],
            height: Fx::from_int(6),
            vel: [Fx::ZERO; 3],
            step: Fx::ONE,
            solid: Some(Solid(&vox)),
        })
        .collect();
    // Place hull #160 at (120, 8, 120) and hull #161 nearby so `hull_near` enters `substeps`.
    hulls[160].pos = [Fx::from_int(120), Fx::from_int(8), Fx::from_int(120)];
    hulls[161].pos = [Fx::from_int(126), Fx::from_int(8), Fx::from_int(120)];
    let make_f = || Fragment {
        id: 99,
        position: V3::new(Fx::from_int(120), Fx::from_int(10), Fx::from_int(120)),
        velocity: V3::new(Fx::from_int(4), Fx::ZERO, Fx::ZERO),
        material: 2,
        paint: None,
        mm: 100,
        basis: IDENTITY,
        mass_g: 100,
        count: 1,
        shape: 1,
        side: 1,
        chunk: None,
        held: 1,
        resting: false,
    };
    let mut f_160 = make_f();
    let mut f_single = make_f();
    advance_fragment(
        &mut f_160,
        &w,
        &tuning.blast,
        &motion,
        Fx::ZERO,
        &hulls,
        &Settled::default(),
        u32::MAX,
        false,
    );
    advance_fragment(
        &mut f_single,
        &w,
        &tuning.blast,
        &motion,
        Fx::ZERO,
        &[hulls[160], hulls[161]],
        &Settled::default(),
        u32::MAX,
        false,
    );
    assert_eq!(
        f_160.position, f_single.position,
        "hull #160 (>128) must get identical `inside` skip semantics as hull #0"
    );
}

#[test]
fn oracle_step_a2_incremental_sources_vs_legacy26_across_wakes_landings_compaction_and_save() {
    struct FlatFloorGen;
    impl voxel::Generator for FlatFloorGen {
        fn material(&self, _: u32, y: u32, _: u32) -> Mat {
            u16::from(y < 8)
        }
    }
    let mut w = voxel::World::new(192, 48, 192, 4096, Box::new(FlatFloorGen));
    // Carve an unsupported chasm at x = 40..56, z = 40..56 so static rubble can own floor!
    for x in 40..56u32 {
        for z in 40..56u32 {
            for y in 0..8u32 {
                w.queue_edit(Edit::dig(x, y, z));
            }
        }
    }
    w.flush();

    let mut b = Bursts::default();
    // Populate 1,250 fragments (>= 1024 parallel threshold) mixing:
    // - supported floor stones (`stable: true`, including multi-page stones crossing x=31..33, 63..65),
    // - elevated roof/unsupported resting stones (`stable: false, moving: false`),
    // - flying stones (`stable: false, moving: true`),
    // - yielding stones (`material == 7`).
    for i in 0..1250u32 {
        let x = 16 + (i % 50) as i32 * 3;
        let z = 16 + (i / 50) as i32 * 3;
        let mode = i % 7;
        let (y, resting, vel, mm, mat): (Fx, bool, V3, u16, Mat) = match mode {
            0..=3 => (Fx::from_ratio(17, 2), true, V3::ZERO, 100, 2),
            4 => (Fx::from_int(14), true, V3::ZERO, 100, 2),
            5 => (Fx::from_int(12), false, V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO), 100, 2),
            _ => (Fx::from_ratio(17, 2), true, V3::ZERO, 100, 7),
        };
        let wide_mm = if x == 31 || x == 64 { 1000 } else { mm };
        b.fragments.push(Fragment {
            id: u64::from(i) + 1,
            position: V3::new(Fx::from_int(x), y, Fx::from_int(z)),
            velocity: vel,
            material: mat,
            paint: None,
            mm: wide_mm,
            basis: IDENTITY,
            mass_g: 100,
            count: 2,
            shape: 3,
            side: 2,
            chunk: None,
            held: i + 1,
            resting,
        });
    }
    b.next_id = 1250;

    let yielding: [Mat; 1] = [7];
    let verify_parity = |b: &Bursts,
                         inc: &nav::vehicle::Rubble,
                         prev_inc: Option<&nav::vehicle::Rubble>,
                         prev_cold: Option<&nav::vehicle::Rubble>| {
        let cold = b.rubble(&w, &yielding, &[]);
        assert_eq!(inc, &cold, "incremental Rubble columns must match cold Rubble");
        assert_eq!(
            inc.sources(),
            cold.sources(),
            "incremental Sources must equal cold Sources"
        );

        // Compute `floor` indices (world contact + stacked `Settled::supports`) to invoke `legacy26_support_sources` oracle.
        let mut floor_indices = Vec::new();
        let mut stacked_indices = Vec::new();
        for (idx, f) in b.fragments.iter().enumerate() {
            if !f.parkable() || yielding.contains(&f.material) {
                continue;
            }
            let (low, high) = f.bounds();
            let mut p = arr(f.position);
            p[1] = p[1].sub(Fx::from_ratio(1, 2));
            if fragment_contact(f, &w, p, low, high, [w.nx, w.ny, w.nz]) {
                floor_indices.push(idx);
            } else {
                stacked_indices.push(idx);
            }
        }
        if !stacked_indices.is_empty() {
            let mut ref_settled = Settled::default();
            let mut ref_queries = SettledQueries::default();
            Settled::around_bounds_into(
                &b.fragments,
                &[],
                |i, _| stacked_indices.contains(&i),
                |_, f| f.bounds(),
                SettledReach::Support,
                &mut ref_settled,
                &mut ref_queries,
                &mut |_| {},
                &|_, _| {},
            );
            for idx in stacked_indices {
                let f = &b.fragments[idx];
                let (low, high) = f.bounds();
                if ref_settled.supports(arr(f.position), low, high, idx as u32) {
                    floor_indices.push(idx);
                }
            }
        }
        let legacy_src = b.legacy26_support_sources(&floor_indices, &yielding);
        assert_eq!(inc.sources(), &legacy_src, "must match legacy26_support_sources");

        // Exact `save_baseline` byte-for-byte parity!
        let mut blob_inc = fx::blob::Blob::new();
        let mut blob_leg = fx::blob::Blob::new();
        inc.sources().save_baseline(&mut blob_inc);
        legacy_src.save_baseline(&mut blob_leg);
        assert_eq!(
            blob_inc.v,
            blob_leg.v,
            "save_baseline bytes must match legacy26_support_sources byte-for-byte"
        );

        // Exact `mark_support_changes` parity!
        if let (Some(pi), Some(pc)) = (prev_inc, prev_cold) {
            let mut ch_inc = nav::vehicle::Changed::default();
            let mut ch_cold = nav::vehicle::Changed::default();
            pi.mark_support_changes(inc, &mut ch_inc);
            pc.mark_support_changes(&cold, &mut ch_cold);
            assert_eq!(ch_inc, ch_cold, "mark_support_changes must match cold diff");
        }

        // Dense query parity (`support_sample`, `support_sample_cell`, `foot_floor_cell`)!
        let r_leg = nav::vehicle::Rubble::from_sorted(
            cold.iter().map(|(&at, &h)| (at, h)).collect(),
        )
        .with_sources(legacy_src);
        let mut p_inc = nav::vehicle::Probe::new(&w).with_rubble(inc);
        let mut p_leg = nav::vehicle::Probe::new(&w).with_rubble(&r_leg);
        for sx in (16..160).step_by(3) {
            for sz in (16..96).step_by(3) {
                let qx = Fx::from_int(sx).add(Fx::from_ratio(1, 3));
                let qz = Fx::from_int(sz).add(Fx::from_ratio(1, 3));
                assert_eq!(p_inc.support_sample(qx, qz), p_leg.support_sample(qx, qz));
                assert_eq!(
                    p_inc.support_sample_cell(qx, Fx::from_int(9), qz),
                    p_leg.support_sample_cell(qx, Fx::from_int(9), qz)
                );
                assert_eq!(
                    p_inc.foot_floor_cell(qx, qz, Fx::from_int(20)),
                    p_leg.foot_floor_cell(qx, qz, Fx::from_int(20))
                );
            }
        }
        cold
    };

    let mut scratch = RubbleScratch::default();
    let cold_chg = nav::vehicle::Changed::everywhere();
    let empty_sources = nav::vehicle::support::Sources::default();

    // Tick 0: Cold initial build recording scratch generation.
    b.sync_settled_index(4);
    let r_inc_0 = b.rubble_with_scratch_incremental(
        &w,
        &yielding,
        &[],
        &mut scratch,
        &|_, _| {},
        Some(&cold_chg),
        Some(&empty_sources),
    );
    assert_eq!(r_inc_0.sources().generation(), 1);
    let r_cold_0 = verify_parity(&b, &r_inc_0, None, None);

    // Tick 1: Early `retain_live` compaction + wakes + landings + in-place static page-crossing edit + out-of-order ID births!
    let removed = BTreeSet::from([1u32, 9u32]);
    b.index
        .compact_by_held(&b.fragments, &removed, true, None);
    retain_live(&mut b.fragments, &removed, |f| f.held, true);
    // Wake 4 static pieces (`stable -> dynamic`):
    for idx in [5usize, 40, 250, 800] {
        b.fragments[idx].resting = false;
        b.fragments[idx].velocity = V3::UP;
    }
    // Land 3 flying pieces onto the floor (`dynamic -> stable`):
    for f in b.fragments.iter_mut().filter(|f| !f.resting).take(3) {
        f.position.y = Fx::from_ratio(17, 2);
        f.resting = true;
        f.velocity = V3::ZERO;
    }
    // Modify an existing static piece in place so it crosses a 32x32 page boundary:
    let mod_f = b
        .fragments
        .iter_mut()
        .find(|f| f.resting && f.material == 2 && f.position.y == Fx::from_ratio(17, 2))
        .unwrap();
    mod_f.position.x = Fx::from_int(63);
    mod_f.mm = 1000;
    let mut dirty_1 = nav::vehicle::Changed::default();
    dirty_1.column(63, mod_f.position.z.to_int_trunc());

    // Append brand-new static & dynamic fragments (including an out-of-order smaller id = 1!):
    b.fragments.push(Fragment {
        id: 1, // Re-inserted smaller ID forces unsorted fallback / merge!
        position: V3::new(Fx::from_int(30), Fx::from_ratio(17, 2), Fx::from_int(30)),
        velocity: V3::ZERO,
        material: 2,
        paint: None,
        mm: 100,
        basis: IDENTITY,
        mass_g: 100,
        count: 1,
        shape: 1,
        side: 1,
        chunk: None,
        held: 5001,
        resting: true,
    });
    b.fragments.push(Fragment {
        id: 2000,
        position: V3::new(Fx::from_int(48), Fx::from_int(11), Fx::from_int(48)),
        velocity: V3::UP,
        material: 2,
        paint: None,
        mm: 100,
        basis: IDENTITY,
        mass_g: 100,
        count: 1,
        shape: 1,
        side: 1,
        chunk: None,
        held: 5002,
        resting: false,
    });

    b.sync_settled_index(4);
    let r_inc_1 = b.rubble_with_scratch_incremental(
        &w,
        &yielding,
        &[],
        &mut scratch,
        &|_, _| {},
        Some(&dirty_1),
        Some(r_inc_0.sources()),
    );
    assert_eq!(r_inc_1.sources().generation(), 2);
    let r_cold_1 = verify_parity(&b, &r_inc_1, Some(&r_inc_0), Some(&r_cold_0));

    // Tick 2: Completely quiet tick where caller retains `r_inc_1` and calls `sync_sources_gen`!
    b.sync_settled_index(4);
    let quiet = nav::vehicle::Changed::default();
    let r_inc_2 = b.rubble_with_scratch_incremental(
        &w,
        &yielding,
        &[],
        &mut scratch,
        &|_, _| {},
        Some(&quiet),
        Some(r_inc_1.sources()),
    );
    assert_eq!(&r_inc_2, &r_inc_1);
    assert_eq!(r_inc_2.sources(), r_inc_1.sources());
    // Simulate `BlastRange::refresh_rubble` keeping `r_inc_1` when unchanged:
    scratch.sync_sources_gen(r_inc_1.sources().generation());

    // Tick 3: Wake one more piece after quiet tick — must STILL run incrementally (`gen: 2 -> 3`)!
    b.fragments[10].resting = false;
    b.fragments[10].velocity = V3::UP;
    b.sync_settled_index(4);
    let r_inc_3 = b.rubble_with_scratch_incremental(
        &w,
        &yielding,
        &[],
        &mut scratch,
        &|_, _| {},
        Some(&quiet),
        Some(r_inc_1.sources()),
    );
    assert_eq!(r_inc_3.sources().generation(), 3);
    verify_parity(&b, &r_inc_3, Some(&r_inc_1), Some(&r_cold_1));
}

#[test]
fn oracle_step_a3_settled_grid_support_verified_cascades_hulls_molten_and_workers_vs_dense() {
    struct ToggleVoxels {
        active: bool,
    }
    impl Voxels for ToggleVoxels {
        fn solid(&self, p: [i32; 3]) -> bool {
            self.active && (38..=42).contains(&p[0]) && (8..=12).contains(&p[1]) && (38..=42).contains(&p[2])
        }
        fn may_overlap_box(&self, lo: [i32; 3], hi: [i32; 3]) -> bool {
            self.active && lo[0] <= 42 && hi[0] >= 38 && lo[1] <= 12 && hi[1] >= 8 && lo[2] <= 42 && hi[2] >= 38
        }
    }

    struct FloorGen;
    impl voxel::Generator for FloorGen {
        fn material(&self, _: u32, y: u32, _: u32) -> Mat {
            u16::from(y < 8)
        }
    }

    let tuning = crate::Tuning::from_ron(include_str!("../../../data/sim.ron")).unwrap();
    let heat_tuning = modding::heat::HeatTuning::from_ron(include_str!("../../../data/heat.ron")).unwrap();
    let mats_src = include_str!("../../../data/materials.ron");
    let liquid_mat = heat_tuning
        .melt_flow
        .iter()
        .flatten()
        .next()
        .map(|p| p.liquid)
        .unwrap_or(2);

    let run_with_workers = |workers: usize| {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        let mut wa = voxel::World::new(160, 64, 160, 8192, Box::new(FloorGen));
        let mut wb = voxel::World::new(160, 64, 160, 8192, Box::new(FloorGen));
        for w in [&mut wa, &mut wb] {
            for x in 20..36u32 {
                w.queue_edit(Edit::put(x, 12, 24, 2));
            }
            w.flush();
        }

        let mut ea = Economy::new(
            modding::Kinds::new(),
            modding::data::materials_from_ron(mats_src).unwrap(),
            2,
            &tuning,
        );
        let mut eb = Economy::new(
            modding::Kinds::new(),
            modding::data::materials_from_ron(mats_src).unwrap(),
            2,
            &tuning,
        );
        let mut a = Bursts::default();
        let mut b = Bursts::default();

        let push_both = |a: &mut Bursts,
                         b: &mut Bursts,
                         ea: &mut Economy,
                         eb: &mut Economy,
                         make: &dyn Fn(u32) -> Fragment| {
            let ha = ea.ledger.create(matter::Kind::Debris, 100, u64::MAX);
            let hb = eb.ledger.create(matter::Kind::Debris, 100, u64::MAX);
            let fa = make(ha);
            let fb = make(hb);
            if fa.resting {
                let p = arr(fa.position).map(Fx::to_int_trunc);
                ea.wrecks.push(Wreck { held: ha, x: p[0], y: p[1], z: p[2] });
                eb.wrecks.push(Wreck { held: hb, x: p[0], y: p[1], z: p[2] });
            }
            a.fragments.push(fa);
            b.fragments.push(fb);
        };

        let mut next_id = 0u64;
        // 1. 1,080 background resting & mergeable stones across 8 pile shards (>= 1024 parallel threshold).
        for i in 0..1080u32 {
            next_id += 1;
            let id = next_id;
            let x = 60 + (i % 36) as i32 * 2;
            let z = 60 + (i / 36) as i32 * 2;
            let resting = i % 19 != 0;
            let y = if resting { Fx::from_ratio(17, 2) } else { Fx::from_int(14) };
            push_both(&mut a, &mut b, &mut ea, &mut eb, &|held| Fragment {
                id,
                position: V3::new(Fx::from_int(x), y, Fx::from_int(z)),
                velocity: if resting { V3::ZERO } else { V3::new(Fx::from_ratio(1, 4), Fx::ZERO, Fx::ZERO) },
                material: 2,
                paint: None,
                mm: 100,
                basis: IDENTITY,
                mass_g: 100,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held,
                resting,
            });
        }

        // 2. 16 stones perched on the elevated shelf `x = 20..36, y = 13, z = 24` for `room == 0` saturation test!
        for x in 20..36i32 {
            next_id += 1;
            let id = next_id;
            push_both(&mut a, &mut b, &mut ea, &mut eb, &|held| Fragment {
                id,
                position: V3::new(Fx::from_int(x), Fx::from_ratio(27, 2), Fx::from_int(24)),
                velocity: V3::ZERO,
                material: 2,
                paint: None,
                mm: 100,
                basis: IDENTITY,
                mass_g: 100,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held,
                resting: true,
            });
        }

        // 3. 4-layer vertical stack at `(14, y, 14)` where bottom layer `layer0_held` will be reclaimed!
        let mut layer0_held_a = 0u32;
        for layer in 0..4i32 {
            next_id += 1;
            let id = next_id;
            let ha = ea.ledger.create(matter::Kind::Debris, 100, u64::MAX);
            let hb = eb.ledger.create(matter::Kind::Debris, 100, u64::MAX);
            if layer == 0 {
                layer0_held_a = ha;
                assert_eq!(ha, hb);
            }
            for (burst, econ, held) in [(&mut a, &mut ea, ha), (&mut b, &mut eb, hb)] {
                let y = Fx::from_ratio(17 + layer * 2, 2);
                burst.fragments.push(Fragment {
                    id,
                    position: V3::new(Fx::from_int(14), y, Fx::from_int(14)),
                    velocity: V3::ZERO,
                    material: 3, // distinct material so stack doesn't pile-merge before cascade!
                    paint: Some([layer as u8 % 4, 0, 0]),
                    mm: 100,
                    basis: IDENTITY,
                    mass_g: 100,
                    count: 1,
                    shape: 1,
                    side: 1,
                    chunk: None,
                    held,
                    resting: true,
                });
                econ.wrecks.push(Wreck { held, x: 14, y: 8 + layer, z: 14 });
            }
        }

        // 4. Stone perched on `ToggleVoxels` hull at `(40, 13.5, 40)` (tests stationary `u.revision` ablation!).
        next_id += 1;
        let hull_rider_id = next_id;
        push_both(&mut a, &mut b, &mut ea, &mut eb, &|held| Fragment {
            id: hull_rider_id,
            position: V3::new(Fx::from_int(40), Fx::from_ratio(27, 2), Fx::from_int(40)),
            velocity: V3::ZERO,
            material: 2,
            paint: None,
            mm: 100,
            basis: IDENTITY,
            mass_g: 100,
            count: 1,
            shape: 1,
            side: 1,
            chunk: None,
            held,
            resting: true,
        });

        // 5. Pair of isolated stones at `(10, 8.5, 50)` and `(11, 8.5, 50)` for moving-hull non-due bulldoze test!
        for x in [10i32, 11] {
            next_id += 1;
            let id = next_id;
            push_both(&mut a, &mut b, &mut ea, &mut eb, &|held| Fragment {
                id,
                position: V3::new(Fx::from_int(x), Fx::from_ratio(17, 2), Fx::from_int(50)),
                velocity: V3::ZERO,
                material: 2,
                paint: Some([2, 1, 0]),
                mm: 100,
                basis: IDENTITY,
                mass_g: 100,
                count: 3,
                shape: 7, // irregular L-shape (`SettledShape`)!
                side: 2,
                chunk: None,
                held,
                resting: true,
            });
        }

        // 6. Airborne molten droplets over settled stones!
        for m_idx in 0..4u64 {
            next_id += 1;
            let id = next_id;
            push_both(&mut a, &mut b, &mut ea, &mut eb, &|held| Fragment {
                id,
                position: V3::new(Fx::from_int(64 + m_idx as i32 * 2), Fx::from_int(13), Fx::from_int(64)),
                velocity: V3::ZERO,
                material: liquid_mat,
                paint: None,
                mm: 100,
                basis: IDENTITY,
                mass_g: 100,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held,
                resting: false,
            });
            a.molten.cells.insert(id, 50_000);
            b.molten.cells.insert(id, 50_000);
        }

        a.next_id = next_id;
        b.next_id = next_id;

        let mut scratch_a = RubbleScratch::default();
        let mut prev_rubble_a = nav::vehicle::Rubble::new();
        let mut toggle_vox = ToggleVoxels { active: true };

        for tick in 0..48u64 {
            let mut t_step = tuning.blast;
            t_step.rest_check_ticks = 4;

            // Tick 6: Dig shelf at `y = 12` WHILE saturating `thermal_reserve` so `room == 0` for ticks 6..11!
            if tick == 6 {
                for w in [&mut wa, &mut wb] {
                    for x in 20..36u32 {
                        w.queue_edit(Edit::dig(x, 12, 24));
                    }
                    w.flush();
                }
            }
            let (thermal_res, dmg_wait) = if (6..11).contains(&tick) {
                (t_step.max_flying, true) // `room == 0` across a full `rest_check_ticks = 4` cycle!
            } else if (11..16).contains(&tick) {
                t_step.max_flying = 64; // Partial room + `damage_waiting = true` (`phase == 1` retry)!
                (60, true)
            } else {
                (0, false)
            };

            // Tick 16: Reclaim bottom stone of 4-layer stack (`A -> B -> C -> D` cascade over ticks 16..28)!
            if tick == 16 {
                let taken = BTreeSet::from([layer0_held_a]);
                ea.ledger.sink(layer0_held_a, u64::MAX, matter::Sink::Annihilation);
                eb.ledger.sink(layer0_held_a, u64::MAX, matter::Sink::Annihilation);
                a.retire_reclaimed(&mut ea, &taken);
                b.retire_reclaimed(&mut eb, &taken);
            }

            // Tick 22: Stationary `ToggleVoxels` loses its solid cells (`u.revision` ablation without moving)!
            if tick == 22 {
                toggle_vox.active = false;
            }

            let mut hulls = vec![Hull {
                pos: [Fx::from_int(40), Fx::from_int(8), Fx::from_int(40)],
                head: if tick >= 18 { fx::angle::FULL / 6 } else { 0 },
                half: [Fx::from_int(3), Fx::from_int(3)],
                height: Fx::from_int(6),
                vel: [Fx::ZERO; 3],
                step: Fx::ONE,
                solid: Some(Solid(&toggle_vox)),
            }];
            // Tick 26: Moving bulldozer hull drives into `(10, 8.5, 50)`!
            if tick == 26 {
                hulls.push(Hull {
                    pos: [Fx::from_int(9), Fx::from_int(8), Fx::from_int(50)],
                    head: 0,
                    half: [Fx::from_int(2), Fx::from_int(2)],
                    height: Fx::from_int(4),
                    vel: [Fx::from_int(2), Fx::ZERO, Fx::ZERO],
                    step: Fx::ZERO,
                    solid: None,
                });
            }
            // Tick 32: Hull dies completely (`hulls` becomes empty)!
            if tick >= 32 {
                hulls.clear();
            }

            let g = crate::gravity_per_tick(&tuning);
            pool.install(|| {
                a.sync_settled_index(t_step.pile_cell);
                let chg = nav::vehicle::Changed::everywhere();
                let ra = a.rubble_with_scratch_incremental(
                    &wa,
                    &[],
                    &hulls,
                    &mut scratch_a,
                    &|_, _| {},
                    Some(&chg),
                    Some(prev_rubble_a.sources()),
                );
                let rb = b.rubble(&wb, &[], &hulls);
                assert_eq!(ra, rb, "rubble mismatch at tick={tick} workers={workers}");
                assert_eq!(ra.sources(), rb.sources(), "sources mismatch at tick={tick} workers={workers}");
                prev_rubble_a = ra;

                a.step_fragments_kernel::<true, true>(
                    &wa,
                    &mut ea,
                    &t_step,
                    g,
                    tick,
                    Surroundings { hulls: &hulls, yielding: &[] },
                    thermal_res,
                    dmg_wait,
                    |_| {},
                    &|_, _| {},
                );
                b.step_fragments_kernel::<false, false>(
                    &wb,
                    &mut eb,
                    &t_step,
                    g,
                    tick,
                    Surroundings { hulls: &hulls, yielding: &[] },
                    thermal_res,
                    dmg_wait,
                    |_| {},
                    &|_, _| {},
                );

                a.step_molten_interacting(&wa, &mut ea, &t_step, &heat_tuning, g, tick, &hulls, |_, _, _| 0, |_, _| {});
                b.step_molten_interacting(&wb, &mut eb, &t_step, &heat_tuning, g, tick, &hulls, |_, _, _| 0, |_, _| {});
            });

            if tick == 30 {
                let empty_busy = std::collections::BTreeSet::new();
                let da = a.drain_settled_world_melt(
                    &mut wa,
                    &mut ea,
                    &t_step,
                    &heat_tuning,
                    &empty_busy,
                    |_| false,
                );
                let db = b.drain_settled_world_melt(
                    &mut wb,
                    &mut eb,
                    &t_step,
                    &heat_tuning,
                    &empty_busy,
                    |_| false,
                );
                assert_eq!(da, db, "drain_settled_world_melt mismatch");
            }

            assert_eq!(a.hash(), b.hash(), "Bursts hash diverged at tick={tick} workers={workers}");
            assert_eq!(a.wakeups, b.wakeups, "wakeups count diverged at tick={tick} workers={workers}");
            assert_eq!(
                ea.wrecks.iter().map(|w| (w.held, w.x, w.y, w.z)).collect::<Vec<_>>(),
                eb.wrecks.iter().map(|w| (w.held, w.x, w.y, w.z)).collect::<Vec<_>>(),
                "wrecks diverged at tick={tick} workers={workers}"
            );
            assert!(ea.balanced() && eb.balanced());

            let (mut ba, mut bb) = (Blob::new(), Blob::new());
            a.save(&mut ba);
            b.save(&mut bb);
            assert_eq!(ba.v, bb.v, "saved Bursts bytes diverged at tick={tick} workers={workers}");
        }

        let mut final_blob = Blob::new();
        a.save(&mut final_blob);
        final_blob.v
    };

    let ref_bytes = run_with_workers(1);
    for w in [2, 4, 8] {
        assert_eq!(
            run_with_workers(w),
            ref_bytes,
            "Step A3 output must be 100% deterministic across 1/2/4/8 Rayon workers"
        );
    }
}

#[test]
fn oracle_step_a3_blast_range_mid_battle_cold_restore_and_unit_revision_wake() {
    let mut config = modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    config.material_energy_j = 45_000_000;
    let mut continuing = crate::blast::BlastRange::new(config);
    continuing.set_physics_workers(4);
    continuing.set_navigation_workers(4);

    // Step until shell impacts and produces live debris!
    for _ in 0..300 {
        continuing.step();
        if !continuing.matter.debris.fragments.is_empty() {
            break;
        }
    }
    for _ in 0..10 {
        continuing.step();
    }
    assert!(!continuing.matter.debris.fragments.is_empty(), "impact must produce live debris");

    // Cold restore mid-battle: `restored` rebuilds `SettledGrid`, `RubbleScratch`, `Sources`,
    // `PileIndex`, and `DebrisEnvTracker` from cold snapshot bytes while `continuing` runs warm!
    let snap = continuing.snapshot();
    let mut restored = crate::blast::BlastRange::restore(continuing.config, &snap).unwrap();
    restored.set_physics_workers(1);
    restored.set_navigation_workers(1);
    assert_eq!(continuing.state_hash(), restored.state_hash());

    for step_idx in 0..30 {
        continuing.step();
        restored.step();
        assert_eq!(
            continuing.state_hash(),
            restored.state_hash(),
            "warm 4-worker BlastRange vs cold-restored 1-worker BlastRange diverged at post-restore step {step_idx}"
        );
    }
    assert_eq!(
        continuing.snapshot(),
        restored.snapshot(),
        "post-restore snapshots must be byte-for-byte identical"
    );
}

#[test]
fn oracle_step_a3_evicted_want_column_and_cross_phase_rubble_parity() {
    use crate::economy::{Economy, Wreck};
    use crate::matter;

    struct FloorGen16;
    impl voxel::Generator for FloorGen16 {
        fn material(&self, _: u32, y: u32, _: u32) -> Mat {
            if y < 16 { 2 } else { 0 }
        }
    }

    let world = voxel::World::new(256, 96, 256, 8192, Box::new(FloorGen16));
    let tuning = crate::Tuning::from_ron(include_str!("../../../data/sim.ron")).unwrap();
    let mats_src = include_str!("../../../data/materials.ron");
    let t = tuning.blast;
    let gravity = crate::gravity_per_tick(&tuning);

    let mut bursts_inc = Bursts::default();
    let mut bursts_ora = Bursts::default();
    let mut e_inc = Economy::new(
        modding::Kinds::new(),
        modding::data::materials_from_ron(mats_src).unwrap(),
        2,
        &tuning,
    );
    let mut e_ora = Economy::new(
        modding::Kinds::new(),
        modding::data::materials_from_ron(mats_src).unwrap(),
        2,
        &tuning,
    );

    let push_both = |a: &mut Bursts,
                     b: &mut Bursts,
                     ea: &mut Economy,
                     eb: &mut Economy,
                     make: &dyn Fn(u32) -> Fragment| {
        let ha = ea.ledger.create(matter::Kind::Debris, 100, u64::MAX);
        let hb = eb.ledger.create(matter::Kind::Debris, 100, u64::MAX);
        let fa = make(ha);
        let fb = make(hb);
        if fa.resting {
            let p = arr(fa.position).map(Fx::to_int_trunc);
            ea.wrecks.push(Wreck {
                held: ha,
                x: p[0],
                y: p[1],
                z: p[2],
            });
            eb.wrecks.push(Wreck {
                held: hb,
                x: p[0],
                y: p[1],
                z: p[2],
            });
        }
        a.fragments.push(fa);
        b.fragments.push(fb);
    };

    // 1. An off-map fragment at index 0 that is swept by `keep_fragments_on_map`,
    //    shifting all surviving fragment indices during `debris_compact` to verify
    //    `phase_moving` never leaks stale pre-compaction indices into subsequent `rubble`.
    let mut next_id = 1u64;
    push_both(&mut bursts_inc, &mut bursts_ora, &mut e_inc, &mut e_ora, &|held| Fragment {
        id: 1,
        position: V3::new(Fx::from_int(-20), Fx::from_int(20), Fx::from_int(-20)),
        velocity: V3::new(Fx::ONE.neg(), Fx::ZERO, Fx::ZERO),
        material: 2,
        paint: None,
        mm: 250,
        basis: IDENTITY,
        mass_g: 100,
        count: 1,
        shape: 1,
        side: 1,
        chunk: None,
        held,
        resting: false,
    });

    // 2. Large multi-cell resting slabs (`mm = 1000`, `side = 4` -> 8-voxel span across
    //    multiple `SETTLED_CELL = 4` cells) partially overlapping the mover's `want`
    //    reach and extending into adjacent cells outside `want.column`.
    for k in 0..24i32 {
        next_id += 1;
        let id = next_id;
        let turn = (k * 1365) & (fx::angle::FULL - 1);
        let (c, s) = (angle::cos(turn), angle::sin(turn));
        let basis = [
            V3::new(c, Fx::ZERO, s),
            V3::UP,
            V3::new(s.neg(), Fx::ZERO, c),
        ];
        let x = Fx::from_ratio(192 + (k % 6) * 3, 2);
        let z = Fx::from_ratio(192 + (k / 6) * 3, 2);
        let y = Fx::from_int(18 + (k % 3) * 2);
        push_both(&mut bursts_inc, &mut bursts_ora, &mut e_inc, &mut e_ora, &|held| Fragment {
            id,
            position: V3::new(x, y, z),
            velocity: V3::ZERO,
            material: 3,
            paint: Some([(k % 4) as u8, 0, 0]),
            mm: 1000,
            basis,
            mass_g: 800,
            count: 64,
            shape: u64::MAX,
            side: 4,
            chunk: None,
            held,
            resting: true,
        });
    }

    // 3. Flying fragments spawned inside a moving hull so `evict` pushes them horizontally
    //    beyond their initial velocity `want` reach into cells partially occupied by the
    //    multi-cell resting slabs above.
    for k in 0..16i32 {
        next_id += 1;
        let id = next_id;
        let x = Fx::from_ratio(400 + (k % 4) * 3, 4);
        let z = Fx::from_ratio(400 + (k / 4) * 3, 4);
        push_both(&mut bursts_inc, &mut bursts_ora, &mut e_inc, &mut e_ora, &|held| Fragment {
            id,
            position: V3::new(x, Fx::from_ratio(37, 2), z),
            velocity: V3::new(Fx::from_ratio(1, 20), Fx::from_ratio(-1, 10), Fx::ZERO),
            material: 2,
            paint: None,
            mm: 500,
            basis: IDENTITY,
            mass_g: 200,
            count: 16,
            shape: 0x0f0f_0f0f,
            side: 4,
            chunk: None,
            held,
            resting: false,
        });
    }
    bursts_inc.next_id = next_id;
    bursts_ora.next_id = next_id;

    let mut scratch_inc = RubbleScratch::default();
    let mut prev_sources: Option<nav::vehicle::support::Sources> = None;

    for step in 0..8u64 {
        let hulls = [Hull {
            pos: [
                Fx::from_int(100 + (step as i32) * 2),
                Fx::from_int(16),
                Fx::from_int(100),
            ],
            head: ((step as i32) * 512) & (fx::angle::FULL - 1),
            half: [Fx::from_int(6), Fx::from_int(6)],
            height: Fx::from_int(8),
            vel: [Fx::from_int(2), Fx::ZERO, Fx::ZERO],
            step: Fx::ONE,
            solid: None,
        }];

        bursts_inc.step_fragments_kernel::<true, true>(
            &world,
            &mut e_inc,
            &t,
            gravity,
            step,
            Surroundings {
                hulls: &hulls,
                yielding: &[],
            },
            0,
            false,
            |_| {},
            &|_, _| {},
        );
        bursts_ora.step_fragments_kernel::<true, false>(
            &world,
            &mut e_ora,
            &t,
            gravity,
            step,
            Surroundings {
                hulls: &hulls,
                yielding: &[],
            },
            0,
            false,
            |_| {},
            &|_, _| {},
        );
        assert_eq!(
            bursts_inc.hash(),
            bursts_ora.hash(),
            "evicted want.column oracle diverged at step={step}"
        );

        bursts_inc.sync_settled_index(t.pile_cell);
        let cold = nav::vehicle::Changed::everywhere();
        let rub_inc = bursts_inc.rubble_with_scratch_incremental(
            &world,
            &[],
            &hulls,
            &mut scratch_inc,
            &|_, _| {},
            Some(&cold),
            prev_sources.as_ref(),
        );
        let rub_ora = bursts_ora.rubble(&world, &[], &hulls);
        assert_eq!(
            rub_inc, rub_ora,
            "post-compaction rubble diverged at step={step}"
        );
        assert_eq!(
            rub_inc.sources(),
            rub_ora.sources(),
            "post-compaction rubble sources diverged at step={step}"
        );
        scratch_inc.sync_sources_gen(rub_inc.sources().generation());
        prev_sources = Some(rub_inc.sources().clone());
    }
}

#[test]
fn oracle_check5_walking_surfaces_debris_rubble_heaps_and_craters_match_pre_stage_a_dense() {
    use crate::blast::battle::Order;
    use crate::blast::walking_arenas::{
        fire_surface_mid_event, setup_surface_case_unissued, EngineSurface,
    };
    use modding::range::RangeUnitKind;

    struct DenseGuard;
    impl Drop for DenseGuard {
        fn drop(&mut self) {
            DENSE_ORACLE_OVERRIDE.with(|c| c.set(false));
        }
    }

    for surface in [
        EngineSurface::DebrisRubbleHeaps,
        EngineSurface::CratersDynamic,
    ] {
        let _reset = DenseGuard;

        DENSE_ORACLE_OVERRIDE.with(|c| c.set(false));
        let (mut stage_a, goal_a) = setup_surface_case_unissued(surface, RangeUnitKind::Commander);
        stage_a.set_physics_workers(4);
        stage_a.set_navigation_workers(4);
        assert!(stage_a.battle_order(0, Order::Move, Some(goal_a)));

        let (mut pre_stage_a, goal_b) = DENSE_ORACLE_OVERRIDE.with(|c| {
            c.set(true);
            let res = setup_surface_case_unissued(surface, RangeUnitKind::Commander);
            c.set(false);
            res
        });
        assert_eq!(goal_a, goal_b);
        pre_stage_a.set_physics_workers(1);
        pre_stage_a.set_navigation_workers(1);
        DENSE_ORACLE_OVERRIDE.with(|c| {
            c.set(true);
            assert!(pre_stage_a.battle_order(0, Order::Move, Some(goal_b)));
            c.set(false);
        });

        assert_eq!(
            stage_a.state_hash(),
            pre_stage_a.state_hash(),
            "{surface:?} initial post-order state_hash diverged"
        );

        let mut mid_a = false;
        let mut mid_b = false;
        for tick in 0..120u32 {
            if !mid_a {
                mid_a = fire_surface_mid_event(&mut stage_a, surface, tick);
            }
            stage_a.step();

            DENSE_ORACLE_OVERRIDE.with(|c| c.set(true));
            if !mid_b {
                mid_b = fire_surface_mid_event(&mut pre_stage_a, surface, tick);
            }
            pre_stage_a.step();
            DENSE_ORACLE_OVERRIDE.with(|c| c.set(false));

            assert_eq!(
                stage_a.rubble,
                pre_stage_a.rubble,
                "{surface:?} Commander rubble diverged at tick={tick}"
            );
            assert_eq!(
                stage_a.rubble.sources(),
                pre_stage_a.rubble.sources(),
                "{surface:?} Commander support sources diverged at tick={tick}"
            );
            assert_eq!(
                stage_a.state_hash(),
                pre_stage_a.state_hash(),
                "{surface:?} Commander state_hash diverged from pre-Stage-A dense oracle at tick={tick}"
            );
        }
    }
}

#[test]
fn oracle_round200_xz_tiles_large_pool_bvh_hulls_tail_compact_and_stacked_witness_parity() {
    use crate::economy::{Economy, Wreck};
    use crate::matter;

    struct FloorGen10;
    impl voxel::Generator for FloorGen10 {
        fn material(&self, _: u32, y: u32, _: u32) -> Mat {
            u16::from(y < 10)
        }
    }

    let tuning = crate::Tuning::from_ron(include_str!("../../../data/sim.ron")).unwrap();
    let mats_src = include_str!("../../../data/materials.ron");
    let mut wa = voxel::World::new(512, 96, 512, 16384, Box::new(FloorGen10));
    let mut wb = voxel::World::new(512, 96, 512, 16384, Box::new(FloorGen10));
    let mut ea = Economy::new(
        modding::Kinds::new(),
        modding::data::materials_from_ron(mats_src).unwrap(),
        2,
        &tuning,
    );
    let mut eb = Economy::new(
        modding::Kinds::new(),
        modding::data::materials_from_ron(mats_src).unwrap(),
        2,
        &tuning,
    );
    let mut a = Bursts::default();
    let mut b = Bursts::default();

    let push_both = |a: &mut Bursts,
                     b: &mut Bursts,
                     ea: &mut Economy,
                     eb: &mut Economy,
                     make: &dyn Fn(u32) -> Fragment| {
        let ha = ea.ledger.create(matter::Kind::Debris, 100, u64::MAX);
        let hb = eb.ledger.create(matter::Kind::Debris, 100, u64::MAX);
        let fa = make(ha);
        let fb = make(hb);
        if fa.resting {
            let p = arr(fa.position).map(Fx::to_int_trunc);
            ea.wrecks.push(Wreck {
                held: ha,
                x: p[0],
                y: p[1],
                z: p[2],
            });
            eb.wrecks.push(Wreck {
                held: hb,
                x: p[0],
                y: p[1],
                z: p[2],
            });
        }
        a.fragments.push(fa);
        b.fragments.push(fb);
    };

    let mut next_id = 0u64;
    // 1. > 4,096 resting stones + 3-layer stacked towers so `small_snapshots` is dropped,
    //    `StackedWitness` parallel stripes (>= 1,024 stacked) run, and tail merges hit `first_donor > 4,100`!
    for idx in 0..1500u32 {
        let gx = 40 + (idx % 50) as i32 * 4;
        let gz = 40 + (idx / 50) as i32 * 4;
        for layer in 0..3i32 {
            next_id += 1;
            let id = next_id;
            let y = Fx::from_ratio(21 + layer * 2, 2);
            push_both(&mut a, &mut b, &mut ea, &mut eb, &|held| Fragment {
                id,
                position: V3::new(Fx::from_int(gx), y, Fx::from_int(gz)),
                velocity: V3::ZERO,
                material: 2 + (layer as u16 % 2),
                paint: Some([(layer as u8) % 4, 0, 0]),
                mm: 100,
                basis: IDENTITY,
                mass_g: 100,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held,
                resting: true,
            });
        }
    }
    assert!(a.fragments.len() > 4096);

    // 2. >= 1,024 tail flying fragments (`1,152` -> exercises parallel `physics_boxes` + parallel `flying_want`)
    //    landing into existing piles (`first_donor > 4,500`) + colliding with 64 BVH hulls!
    for k in 0..1152u32 {
        next_id += 1;
        let id = next_id;
        let gx = 32 + (k % 48) as i32 * 8;
        let gz = 32 + ((k / 48) % 24) as i32 * 16;
        let shape: u64 = if k % 3 == 0 { 7 } else { 3 };
        let count = shape.count_ones();
        push_both(&mut a, &mut b, &mut ea, &mut eb, &|held| Fragment {
            id,
            position: V3::new(
                Fx::from_int(gx),
                Fx::from_ratio(25 + (k % 9) as i32, 2),
                Fx::from_int(gz),
            ),
            velocity: V3::new(
                Fx::from_ratio((k % 3) as i32 - 1, 3),
                Fx::from_ratio(-1, 2),
                Fx::from_ratio(1, 4),
            ),
            material: 2,
            paint: Some([0, 0, 0]),
            mm: 100,
            basis: IDENTITY,
            mass_g: 100,
            count,
            shape,
            side: 2,
            chunk: None,
            held,
            resting: false,
        });
    }
    a.next_id = next_id;
    b.next_id = next_id;

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    let mut scratch_a = RubbleScratch::default();
    let mut prev_sources_a: Option<nav::vehicle::support::Sources> = None;
    let g = crate::gravity_per_tick(&tuning);

    for tick in 0..16u64 {
        let mut t_step = tuning.blast;
        t_step.rest_check_ticks = 4;

        // 64 hulls (>= MIN_HULLS = 16 -> BVH active), including a giant factory-scale hull!
        let mut hulls: Vec<Hull<'_>> = (0..64)
            .map(|i| {
                if i == 0 {
                    // Giant `KilFactoryT1`-scale hull spanning ~300x120x200 world units!
                    Hull {
                        pos: [
                            Fx::from_int(320 + (tick as i32 % 2)),
                            Fx::from_int(10),
                            Fx::from_int(320),
                        ],
                        head: (tick as i32 * 64) & (fx::angle::FULL - 1),
                        half: [Fx::from_int(150), Fx::from_int(100)],
                        height: Fx::from_int(60),
                        vel: [Fx::from_ratio(1, 4), Fx::ZERO, Fx::ZERO],
                        step: Fx::ONE,
                        solid: None,
                    }
                } else {
                    Hull {
                        pos: [
                            Fx::from_int(44 + ((i * 11) % 180) as i32 + (tick as i32)),
                            Fx::from_int(10),
                            Fx::from_int(44 + ((i * 17) % 120) as i32),
                        ],
                        head: ((i as i32 * 977) + (tick as i32 * 128)) & (fx::angle::FULL - 1),
                        half: [Fx::from_int(3), Fx::from_int(2)],
                        height: Fx::from_int(5),
                        vel: if i % 3 == 0 {
                            [Fx::ONE, Fx::ZERO, Fx::ZERO]
                        } else {
                            [Fx::ZERO; 3]
                        },
                        step: Fx::ONE,
                        solid: None,
                    }
                }
            })
            .collect();

        // Tick 8: dig under two stacked towers to invalidate both `SlotFloorProof` and `StackedWitness`!
        let mut chg = nav::vehicle::Changed::default();
        if tick == 0 {
            chg = nav::vehicle::Changed::everywhere();
        } else if tick == 8 {
            for w in [&mut wa, &mut wb] {
                for x in 40..49u32 {
                    w.queue_edit(Edit::dig(x, 9, 40));
                }
                w.flush();
            }
            a.index.notify_world_edits(wa.edits());
            for x in 40..49i32 {
                chg.column(x, 40);
            }
            hulls.truncate(32);
        } else if tick == 10 {
            // Spawn new fragments that reuse retired donor `held` IDs from `Ledger::free`
            // plus an extreme high-altitude stone (`y = 200_000`, `cy > i16::MAX`)!
            for s_i in 0..16u32 {
                next_id += 1;
                let id = next_id;
                let y = if s_i == 0 {
                    Fx::from_int(200_000)
                } else {
                    Fx::from_ratio(25, 2)
                };
                push_both(&mut a, &mut b, &mut ea, &mut eb, &|held| Fragment {
                    id,
                    position: V3::new(
                        Fx::from_int(52 + s_i as i32 * 4),
                        y,
                        Fx::from_int(52),
                    ),
                    velocity: V3::ZERO,
                    material: 2,
                    paint: Some([0, 0, 0]),
                    mm: 100,
                    basis: IDENTITY,
                    mass_g: 100,
                    count: 1,
                    shape: 1,
                    side: 1,
                    chunk: None,
                    held,
                    resting: true,
                });
            }
            a.next_id = next_id;
            b.next_id = next_id;
        }

        // Tick 4..6: saturate `thermal_reserve` (`init_room == 0`) to exercise `can_wake_resting == false`!
        let thermal_res = if (4..6).contains(&tick) {
            t_step.max_flying
        } else {
            0
        };

        pool.install(|| {
            a.sync_settled_index(t_step.pile_cell);
            assert!(
                a.index.has_unique_held,
                "live_held_bits must preserve has_unique_held across Ledger::release recycling"
            );
            let rubble_trace = crate::task_trace::Trace::default();
            let ra = a.rubble_with_scratch_incremental(
                &wa,
                &[],
                &hulls,
                &mut scratch_a,
                &|stage, ev| rubble_trace.record(stage, ev),
                Some(&chg),
                prev_sources_a.as_ref(),
            );
            rubble_trace.balanced(&[
                "physics_rubble_floor",
                "physics_rubble_gather",
                "physics_rubble_columns",
                "physics_rubble_publish",
            ]);
            let rb = b.rubble(&wb, &[], &hulls);
            assert_eq!(ra, rb, "round200 rubble mismatch at tick={tick}");
            assert_eq!(
                ra.sources(),
                rb.sources(),
                "round200 sources mismatch at tick={tick}"
            );
            scratch_a.sync_sources_gen(ra.sources().generation());
            prev_sources_a = Some(ra.sources().clone());

            let debris_trace = crate::task_trace::Trace::default();
            a.step_fragments_kernel::<true, true>(
                &wa,
                &mut ea,
                &t_step,
                g,
                tick,
                Surroundings {
                    hulls: &hulls,
                    yielding: &[],
                },
                thermal_res,
                tick % 2 == 1,
                |_| {},
                &|stage, ev| debris_trace.record(stage, ev),
            );
            debris_trace.balanced(&[
                "physics_cells",
                "physics_boxes",
                "physics_queries",
                "physics_candidates",
                "physics_wake",
            ]);
            b.step_fragments_kernel::<false, false>(
                &wb,
                &mut eb,
                &t_step,
                g,
                tick,
                Surroundings {
                    hulls: &hulls,
                    yielding: &[],
                },
                thermal_res,
                tick % 2 == 1,
                |_| {},
                &|_, _| {},
            );
        });

        assert_eq!(a.hash(), b.hash(), "round200 Bursts hash diverged at tick={tick}");
        assert_eq!(a.wakeups, b.wakeups, "round200 wakeups diverged at tick={tick}");
        assert_eq!(
            ea.wrecks.iter().map(|w| (w.held, w.x, w.y, w.z)).collect::<Vec<_>>(),
            eb.wrecks.iter().map(|w| (w.held, w.x, w.y, w.z)).collect::<Vec<_>>(),
            "round200 wrecks diverged at tick={tick}"
        );
        assert!(ea.balanced() && eb.balanced());
    }
}

#[test]
fn oracle_round214_out_of_band_world_mutations_multi_flush_and_shared_rubble_scratch() {
    struct FloorGen;
    impl voxel::Generator for FloorGen {
        fn material(&self, _x: u32, y: u32, _z: u32) -> Mat {
            if y < 8 { 2 } else { 0 }
        }
    }

    // 1. Two separate `Bursts`/`World` instances sharing one `RubbleScratch` must never cross-pollute `SlotFloorProof`.
    let mut w1 = voxel::World::new(64, 32, 64, 4096, Box::new(FloorGen));
    let w2 = voxel::World::new(64, 32, 64, 4096, Box::new(FloorGen));
    w1.queue_edit(Edit::dig(20, 7, 20));
    w1.flush();

    let make_stone = |id: u64| Fragment {
        id,
        position: V3::new(
            Fx::from_ratio(41, 2),
            Fx::from_ratio(161, 20),
            Fx::from_ratio(41, 2),
        ),
        velocity: V3::ZERO,
        material: 2,
        paint: None,
        mm: 100,
        basis: IDENTITY,
        mass_g: 100,
        count: 1,
        shape: 1,
        side: 1,
        chunk: None,
        held: 0,
        resting: true,
    };
    let mut b1 = Bursts::default();
    let mut b2 = Bursts::default();
    b1.fragments.push(make_stone(1));
    b2.fragments.push(make_stone(1));
    b1.sync_settled_index(4);
    b2.sync_settled_index(4);

    let mut shared_scratch = RubbleScratch::default();
    let empty_changed = nav::vehicle::Changed::default();
    let r2_warm = b2.rubble_with_scratch_incremental(
        &w2,
        &[],
        &[],
        &mut shared_scratch,
        &|_, _| {},
        Some(&empty_changed),
        None,
    );
    assert_eq!(r2_warm, b2.rubble(&w2, &[], &[]), "w2 stone sits on world y=8");
    // Now reuse `shared_scratch` on `(b1, w1)` with `Some(&empty_changed)`: `w1` dug `(20,7,20)` so stone is unsupported!
    let r1_reused = b1.rubble_with_scratch_incremental(
        &w1,
        &[],
        &[],
        &mut shared_scratch,
        &|_, _| {},
        Some(&empty_changed),
        None,
    );
    assert_eq!(r1_reused, b1.rubble(&w1, &[], &[]), "shared RubbleScratch leaked stale SlotFloorProof across instances");

    // 2. Standalone multi-flush (>64 edits in flush #1 + non-empty unrelated flush #2) must still wake unsupported stones.
    let tuning = crate::Tuning::from_ron(include_str!("../../../data/sim.ron")).unwrap();
    let mats_src = include_str!("../../../data/materials.ron");
    let mut wa = voxel::World::new(128, 32, 128, 4096, Box::new(FloorGen));
    let mut wb = voxel::World::new(128, 32, 128, 4096, Box::new(FloorGen));
    let mut ea = Economy::new(modding::Kinds::new(), modding::data::materials_from_ron(mats_src).unwrap(), 2, &tuning);
    let mut eb = Economy::new(modding::Kinds::new(), modding::data::materials_from_ron(mats_src).unwrap(), 2, &tuning);
    let mut a = Bursts::default();
    let mut b = Bursts::default();
    let ha = ea.ledger.create(matter::Kind::Debris, 100, u64::MAX);
    let hb = eb.ledger.create(matter::Kind::Debris, 100, u64::MAX);
    let mut stone_a = make_stone(5); // phase != 0 on tick 0 so it tests deferred `support_due`!
    stone_a.held = ha;
    let mut stone_b = make_stone(5);
    stone_b.held = hb;
    a.fragments.push(stone_a);
    b.fragments.push(stone_b);
    ea.wrecks.push(Wreck { held: ha, x: 20, y: 8, z: 20 });
    eb.wrecks.push(Wreck { held: hb, x: 20, y: 8, z: 20 });

    let g = crate::gravity_per_tick(&tuning);
    a.step_fragments_kernel::<true, true>(&wa, &mut ea, &tuning.blast, g, 0, Surroundings { hulls: &[], yielding: &[] }, 0, false, |_| {}, &|_, _| {});
    b.step_fragments_kernel::<false, false>(&wb, &mut eb, &tuning.blast, g, 0, Surroundings { hulls: &[], yielding: &[] }, 0, false, |_| {}, &|_, _| {});

    // Out-of-band Flush #1: > 64 unrelated digs PLUS dig at `(20, 7, 20)` (past index 64!), followed by Flush #2 elsewhere!
    for w in [&mut wa, &mut wb] {
        for x in 40..110u32 {
            w.queue_edit(Edit::dig(x, 7, 90));
        }
        w.queue_edit(Edit::dig(20, 7, 20));
        w.flush();
        w.queue_edit(Edit::dig(115, 7, 90));
        w.flush();
    }
    for tick in 1..=10u64 {
        a.step_fragments_kernel::<true, true>(&wa, &mut ea, &tuning.blast, g, tick, Surroundings { hulls: &[], yielding: &[] }, 0, false, |_| {}, &|_, _| {});
        b.step_fragments_kernel::<false, false>(&wb, &mut eb, &tuning.blast, g, tick, Surroundings { hulls: &[], yielding: &[] }, 0, false, |_| {}, &|_, _| {});
        assert_eq!(a.hash(), b.hash(), "multi-flush standalone env diverged at tick={tick}");
    }
    assert!(a.fragments[0].position.y < Fx::from_int(8), "stone failed to fall after multi-flush out-of-band dig");
}
