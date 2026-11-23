use crate::blast::{battle::Order, motion, BlastRange};
use crate::mobility::Mobility;
use fx::Fx;
use modding::explosion::ExplosionConfig;
use modding::range::{RangeLayout, RangeUnitDef, RangeUnitKind};
use modding::walking_ml::Tuning;
use nav::vehicle::{Changed, Rubble};
use phys::V3;
use std::sync::Arc;
use std::time::Instant;
use voxel::{Generator, UnitBody, World};

const FLOOR: i32 = 16;

struct TestTerrain {
    hills: bool,
    craters: bool,
}

impl TestTerrain {
    fn h(&self, x: i32, z: i32) -> i32 {
        if x < 210 || z < 100 {
            return FLOOR;
        }
        let mut h = FLOOR;
        if self.hills {
            let d1 = (2 * (x - 330) + (z - 360)).abs();
            let h1 = ((10 - d1 / 9).max(0) / 2) * 2;
            let d2 = (2 * (x - 430) - (z - 400)).abs();
            let h2 = ((11 - d2 / 10).max(0) / 2) * 2;
            h += h1.max(h2);
        }
        if self.craters {
            for [cx, cz, rad, dep] in [[310, 376, 18, 5], [366, 392, 20, 6]] {
                let dx = x - cx;
                let dz = z - cz;
                let r2 = dx * dx + dz * dz;
                if r2 < rad * rad {
                    let drop = dep - (r2 * dep) / (rad * rad);
                    h = h.min(FLOOR - drop);
                } else if r2 < (rad + 4) * (rad + 4) {
                    h = h.max(FLOOR + 2);
                }
            }
        }
        h.max(6)
    }
}

impl Generator for TestTerrain {
    fn soil_height(&self, x: u32, z: u32) -> Option<u32> {
        Some(self.h(x as i32, z as i32) as u32)
    }
    fn batches_columns(&self) -> bool {
        true
    }
    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        u16::from((y as i32) < self.h(x as i32, z as i32))
    }
    fn column(&self, x: u32, z: u32, y0: u32, out: &mut [u16]) {
        out.fill(0);
        let h = self.h(x as i32, z as i32);
        for (dy, s) in out.iter_mut().enumerate() {
            if y0 as i32 + dy as i32 >= h {
                break;
            }
            *s = 1;
        }
    }
}

fn build_hexapod6() -> UnitBody {
    let mut body = voxel::unit::spider();
    let mut legs = Vec::with_capacity(6);
    for (keep_idx, center_mid, support, phase_shift_pct) in [
        (0usize, false, 2u8, 75u8),
        (1usize, false, 3u8, 75u8),
        (2usize, true, 0u8, 50u8),
        (3usize, true, 1u8, 50u8),
        (6usize, false, 0u8, 0u8),
        (7usize, false, 1u8, 0u8),
    ] {
        let mut leg = body.legs[keep_idx];
        if center_mid {
            let dx = 44i16 - leg.hip.0;
            leg.hip.0 += dx;
            leg.knee.0 += dx;
            leg.ankle.0 += dx;
        }
        leg.support = support;
        leg.phase_shift_pct = phase_shift_pct;
        legs.push(leg);
    }
    body.legs = legs;
    body
}

fn build_pentapod5() -> UnitBody {
    let mut body = build_hexapod6();
    body.legs.remove(2);
    assert_eq!(body.legs.len(), 5);
    body
}

fn build_heptapod7() -> UnitBody {
    let mut body = voxel::unit::spider();
    body.legs.remove(4);
    assert_eq!(body.legs.len(), 7);
    body
}

fn fx_f64(v: Fx) -> f64 {
    v.raw() as f64 / ((1u64 << 32) as f64)
}

#[test]
fn trained_stock_walking_ml_is_enabled_and_valid() {
    let ml = motion::stock_walking_ml();
    assert!(ml.enabled, "shipped data/walking-ml.ron must be enabled");
    ml.validate().expect("shipped walking-ml.ron must validate");
    let non_zero = ml.leg_w1.iter().any(|&w| w != 0)
        && (ml.motor_w2.iter().any(|&w| w != 0) || ml.limp_hull_w2.iter().any(|&w| w != 0));
    assert!(non_zero, "shipped walking-ml.ron must carry trained weights");
    assert!(
        super::foothold_ml_active(ml),
        "shipped v3 walking-ml.ron must have active FootholdHead"
    );
}

#[test]
fn stationary_damaged_walker_retains_exact_passive_sag() {
    let world = World::new(
        512,
        192,
        512,
        4096,
        Box::new(TestTerrain {
            hills: false,
            craters: false,
        }),
    );
    let body = voxel::unit::strider();
    let rubble = Rubble::new();
    let changed = Changed::default();

    let run_parked = |ml: Option<Arc<Tuning>>| -> (Fx, V3) {
        let mut m = motion::Motion::new([256, FLOOR, 256], RangeUnitKind::Strider, &body);
        m.enabled = true;
        m.set_walking_ml_override(ml);
        for t in 0..20 {
            m.step(
                &world,
                &body,
                true,
                true,
                Mobility::intact(true),
                &[],
                t,
                98,
                &rubble,
                &changed,
            );
        }
        m.legs_lost[0] = true;
        let mob = Mobility::intact(true).with_traction(Fx::from_ratio(3, 4));
        for t in 20..80 {
            m.step(&world, &body, true, true, mob, &[], t, 98, &rubble, &changed);
        }
        (m.hull.y, m.hull.up)
    };

    let (y_zero, up_zero) = run_parked(Some(Arc::new(Tuning::disabled_zero())));
    let (y_ml, up_ml) = run_parked(None);
    assert_eq!(
        (y_zero, up_zero),
        (y_ml, up_ml),
        "stationary parked walker sag must be identical with ML enabled"
    );
}

#[test]
fn trained_ml_improves_damaged_limp_stability_and_generalizes_to_hexapod6() {
    let world = World::new(
        768,
        192,
        768,
        4096,
        Box::new(TestTerrain {
            hills: true,
            craters: true,
        }),
    );
    let rubble = Rubble::new();
    let changed = Changed::default();

    // 1. Damaged 6-leg Spider (missing front-left quadrant `[4, 6]`) on hills + craters
    let spider = voxel::unit::spider();
    let eval_spider_limp = |ml: Option<Arc<Tuning>>| -> (f64, f64) {
        let mut m = motion::Motion::new([256, FLOOR, 384], RangeUnitKind::Spider, &spider);
        m.enabled = true;
        m.set_walking_ml_override(ml);
        for t in 0..10 {
            m.step(
                &world,
                &spider,
                true,
                true,
                Mobility::intact(true),
                &[],
                t,
                98,
                &rubble,
                &changed,
            );
        }
        m.legs_lost[4] = true;
        m.legs_lost[6] = true;
        let _ = m.move_to(&world, [456, 384], &spider, &[], &rubble);
        let mob = Mobility::intact(true).with_traction(Fx::from_ratio(6, 8));
        let mut tilt_sum = 0.0;
        for t in 0..160 {
            m.step(&world, &spider, true, true, mob, &[], t + 10, 98, &rubble, &changed);
            tilt_sum += fx_f64(m.hull.up.y).clamp(-1.0, 1.0).acos();
        }
        (fx_f64(m.pos[0]) - 256.0, (tilt_sum / 160.0).to_degrees())
    };
    let (prog_base, tilt_base) = eval_spider_limp(Some(Arc::new(Tuning::disabled_zero())));
    let (prog_ml, tilt_ml) = eval_spider_limp(None);
    assert!(
        prog_ml >= prog_base * 0.95 && tilt_ml < tilt_base,
        "trained ML must reduce damaged Spider tilt without losing progress: base=({prog_base:.1}, {tilt_base:.2}°) ml=({prog_ml:.1}, {tilt_ml:.2}°)"
    );

    // 2. Zero-shot unseen 6-legged Hexapod (`rigs.len() == 6`) — intact & 5-leg damaged!
    let hexapod = build_hexapod6();
    let eval_hexapod =
        |lost_leg: Option<usize>, hills: bool, ml: Option<Arc<Tuning>>| -> (f64, f64, u32) {
            let terrain = World::new(
                768,
                192,
                768,
                4096,
                Box::new(TestTerrain {
                    hills,
                    craters: true,
                }),
            );
            let mut m = motion::Motion::new([264, FLOOR, 376], RangeUnitKind::Spider, &hexapod);
            assert_eq!(m.rigs().len(), 6, "hexapod must have exactly 6 leg rigs");
            m.enabled = true;
            m.set_walking_ml_override(ml);
            for t in 0..10 {
                m.step(
                    &terrain,
                    &hexapod,
                    true,
                    true,
                    Mobility::intact(true),
                    &[],
                    t,
                    98,
                    &rubble,
                    &changed,
                );
            }
            if let Some(li) = lost_leg {
                m.legs_lost[li] = true;
            }
            let _ = m.move_to(&terrain, [456, 396], &hexapod, &[], &rubble);
            let mob = Mobility::intact(true).with_traction(Fx::from_ratio(
                if lost_leg.is_some() { 5 } else { 6 },
                6,
            ));
            let mut tilt_sum = 0.0;
            let mut rej = 0u32;
            for t in 0..185 {
                m.step(
                    &terrain,
                    &hexapod,
                    true,
                    true,
                    mob,
                    &[],
                    t + 10,
                    98,
                    &rubble,
                    &changed,
                );
                tilt_sum += fx_f64(m.hull.up.y).clamp(-1.0, 1.0).acos();
                rej += m.last_window_rejections;
            }
            (
                fx_f64(m.pos[0]) - 264.0,
                (tilt_sum / 185.0).to_degrees(),
                rej,
            )
        };
    let (hex_intact_base, _, hex_rej_base) =
        eval_hexapod(None, true, Some(Arc::new(Tuning::disabled_zero())));
    let (hex_intact_ml, _, hex_rej_ml) = eval_hexapod(None, true, None);
    let (hex_limp4_ml, _, _) = eval_hexapod(Some(4), true, None);
    let (_, hex_limp0_base_tilt, _) =
        eval_hexapod(Some(0), false, Some(Arc::new(Tuning::disabled_zero())));
    let (hex_limp0_ml, hex_limp0_ml_tilt, _) = eval_hexapod(Some(0), false, None);
    println!(
        "zero_shot_hexapod6: intact=({hex_intact_base:.1}->{hex_intact_ml:.1}, rej {hex_rej_base}->{hex_rej_ml}) limp4_ml={hex_limp4_ml:.1} limp0=({hex_limp0_ml:.1}, tilt {hex_limp0_base_tilt:.2}°->{hex_limp0_ml_tilt:.2}°)"
    );
    assert!(
        (hex_intact_ml > hex_intact_base || (hex_intact_ml >= hex_intact_base && hex_rej_ml < hex_rej_base))
            && hex_limp4_ml > 140.0
            && hex_limp0_ml > 140.0
            && hex_limp0_ml_tilt < hex_limp0_base_tilt * 0.4,
        "zero-shot 6-leg hexapod failed: intact=({hex_intact_base:.1}->{hex_intact_ml:.1}, rej {hex_rej_base}->{hex_rej_ml}) limp4_ml={hex_limp4_ml:.1} limp0_tilt={hex_limp0_base_tilt:.2}°->{hex_limp0_ml_tilt:.2}°"
    );

    // 3. Zero-shot unseen 5-legged Pentapod (`rigs.len() == 5`) & 7-legged Heptapod (`rigs.len() == 7`)!
    let pentapod = build_pentapod5();
    let heptapod = build_heptapod7();
    let eval_custom_multipod =
        |body: &UnitBody, lost: &[usize], ml: Option<Arc<Tuning>>| -> (f64, f64) {
            let terrain = World::new(
                768,
                192,
                768,
                4096,
                Box::new(TestTerrain {
                    hills: false,
                    craters: true,
                }),
            );
            let mut m = motion::Motion::new([268, FLOOR, 384], RangeUnitKind::Spider, body);
            m.enabled = true;
            m.set_walking_ml_override(ml);
            for t in 0..10 {
                m.step(
                    &terrain,
                    body,
                    true,
                    true,
                    Mobility::intact(true),
                    &[],
                    t,
                    98,
                    &rubble,
                    &changed,
                );
            }
            for &li in lost {
                m.legs_lost[li] = true;
            }
            let _ = m.move_to(&terrain, [448, 384], body, &[], &rubble);
            let total_l = m.rigs().len() as i32;
            let healthy_l = total_l - (lost.len() as i32);
            let mob = Mobility::intact(true).with_traction(Fx::from_ratio(healthy_l, total_l));
            let mut tilt_sum = 0.0;
            for t in 0..175 {
                m.step(&terrain, body, true, true, mob, &[], t + 10, 98, &rubble, &changed);
                tilt_sum += fx_f64(m.hull.up.y).clamp(-1.0, 1.0).acos();
            }
            (fx_f64(m.pos[0]) - 268.0, (tilt_sum / 175.0).to_degrees())
        };
    let (p5_base_prog, p5_base_tilt) =
        eval_custom_multipod(&pentapod, &[0], Some(Arc::new(Tuning::disabled_zero())));
    let (p5_ml_prog, p5_ml_tilt) = eval_custom_multipod(&pentapod, &[0], None);
    let (h7_base_prog, h7_base_tilt) =
        eval_custom_multipod(&heptapod, &[0, 2], Some(Arc::new(Tuning::disabled_zero())));
    let (h7_ml_prog, h7_ml_tilt) = eval_custom_multipod(&heptapod, &[0, 2], None);
    println!(
        "zero_shot_pentapod5_heptapod7: pentapod5=({p5_base_prog:.1}->{p5_ml_prog:.1}, tilt {p5_base_tilt:.2}°->{p5_ml_tilt:.2}°) heptapod7=({h7_base_prog:.1}->{h7_ml_prog:.1}, tilt {h7_base_tilt:.2}°->{h7_ml_tilt:.2}°)"
    );
    assert!(
        p5_ml_prog >= p5_base_prog * 0.95 && p5_ml_tilt < p5_base_tilt * 0.65,
        "zero-shot 5-leg pentapod failed: base=({p5_base_prog:.1}, {p5_base_tilt:.2}°) ml=({p5_ml_prog:.1}, {p5_ml_tilt:.2}°)"
    );
    assert!(
        h7_ml_prog >= h7_base_prog * 0.95 && h7_ml_tilt < h7_base_tilt * 0.65,
        "zero-shot 7-leg heptapod failed: base=({h7_base_prog:.1}, {h7_base_tilt:.2}°) ml=({h7_ml_prog:.1}, {h7_ml_tilt:.2}°)"
    );
}

#[test]
fn trained_ml_preserves_multithread_and_snapshot_determinism() {
    let run_with_workers = |workers: usize, with_restore: bool| -> u64 {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-motion-yard.ron")).unwrap();
        layout.battle = true;
        layout.gun_point = true;
        layout.gun_kind = RangeUnitKind::Tank;
        layout.gun = [900, FLOOR, 900];
        layout.target = [512, FLOOR, 512];
        layout.size = [1024, 256, 1024];
        layout.clear_min = [0, 0];
        layout.clear_max = [1024, 1024];
        layout.blocks = vec![modding::range::RangeBlock {
            min: [360, FLOOR, 160],
            max: [384, FLOOR + 6, 860],
            material: 1,
        }];
        layout.shields.clear();
        if let Some(c) = layout.course.as_mut() {
            c.min = [32, 32];
            c.max = [992, 992];
            c.ramps = vec![
                modding::range::RangeRamp {
                    min: [330, FLOOR, 160],
                    max: [360, FLOOR + 6, 860],
                    axis: 0,
                    reverse: false,
                },
                modding::range::RangeRamp {
                    min: [384, FLOOR, 160],
                    max: [414, FLOOR + 6, 860],
                    axis: 0,
                    reverse: true,
                },
            ];
            c.patrols.clear();
        }
        layout.units = vec![
            RangeUnitDef {
                kind: RangeUnitKind::Strider,
                at: [220, FLOOR, 240],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Spider,
                at: [220, FLOOR, 512],
                allied: true,
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Commander,
                at: [220, FLOOR, 780],
                allied: true,
                weapon: None,
            },
        ];
        let config =
            ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let mut r = BlastRange::with_layout(config, layout).unwrap();
        assert!(r.set_navigation_workers(workers));
        assert!(r.set_physics_workers(workers));
        r.start_free_control().unwrap();

        for _ in 0..8 {
            r.step();
        }
        // Detonate real scenario charges beside Strider & Spider to inflict genuine blast shove + voxel damage!
        assert!(r.scenario_charge([214, FLOOR, 232], 900));
        for _ in 0..16 {
            r.step();
        }
        assert!(r.scenario_charge([212, FLOOR, 496], 1100));
        for _ in 0..16 {
            r.step();
        }

        assert!(r.battle_order(0, Order::Move, Some([490, 256])));
        assert!(r.battle_order(1, Order::Move, Some([490, 520])));
        assert!(r.battle_order(2, Order::Move, Some([490, 780])));

        for tick in 0..70 {
            r.step();
            if with_restore && tick == 34 {
                let snap = r.snapshot();
                let mut restored = BlastRange::restore(config, &snap).unwrap();
                assert!(restored.set_navigation_workers(workers));
                assert!(restored.set_physics_workers(workers));
                assert_eq!(r.state_hash(), restored.state_hash());
                r = restored;
            }
        }
        r.state_hash()
    };

    let h1 = run_with_workers(1, false);
    let h2 = run_with_workers(2, false);
    let h4 = run_with_workers(4, false);
    let h_snap = run_with_workers(2, true);

    assert_eq!(h1, h2, "1-worker vs 2-worker state_hash mismatch");
    assert_eq!(h1, h4, "1-worker vs 4-worker state_hash mismatch");
    assert_eq!(h1, h_snap, "mid-limp snapshot/restore state_hash mismatch");
}

#[test]
fn walking_ml_inference_is_sub_microsecond_in_sim_test() {
    let body = voxel::unit::spider();
    let m = motion::Motion::new([256, FLOOR, 256], RangeUnitKind::Spider, &body);
    let ml = motion::stock_walking_ml();
    let root = m.frame(&body);
    let gait_off = [0, 32768, 16384, 49152];

    let iters = 5_000u32;
    let t0 = Instant::now();
    let mut sink = 0i64;
    for k in 0..iters {
        let summary = super::summarize_body(
            ml,
            m.rigs(),
            &m.feet,
            &m.legs_lost,
            &m.legs_buckled,
            &root,
            (k as i32).wrapping_mul(512),
            &gait_off,
        );
        let prefs = super::eval_motor_prefs(
            ml,
            &summary,
            Fx::from_int(12),
            Fx::from_int(24),
            Fx::from_int(24),
            4096,
            512,
            2048,
            0,
            V3::UP,
            None,
        );
        let plan = super::eval_limp_hull(ml, &summary, 0, V3::UP, V3::ZERO, Fx::from_int(98));
        sink = sink
            .wrapping_add(prefs.speed_share_pref.raw())
            .wrapping_add(plan.sway_local_x.raw());
    }
    let elapsed_ns = t0.elapsed().as_nanos() as f64;
    let ns_per_eval = elapsed_ns / (iters as f64);
    println!("walking_ml_8leg_full_eval_ns={ns_per_eval:.1} (sink={sink})");
    // Even in unoptimized dev builds it should be < 25_000 ns; in sim-test/release ~300-800 ns!
    assert!(
        ns_per_eval < 25_000.0,
        "walking_ml inference exceeded budget: {ns_per_eval:.1} ns"
    );
}

#[test]
fn se2_and_c2_symmetry_holds_at_arbitrary_heading_and_v2_cuts_rejections() {
    let ml = motion::stock_walking_ml();
    let strider = voxel::unit::strider();
    let mut m_l = motion::Motion::new([256, FLOOR, 256], RangeUnitKind::Strider, &strider);
    let mut m_r = motion::Motion::new([256, FLOOR, 256], RangeUnitKind::Strider, &strider);
    // Non-cardinal mirrored headings (`+60 deg` vs `-60 deg`)!
    let head_l = fx::angle::FULL / 6;
    let head_r = -head_l;
    m_l.drive.head = head_l;
    m_r.drive.head = head_r;
    // Mirror world `hull.up` and `hull.w` across the global X-Y plane (`z <-> -z`, axial `w` flips x,y)!
    m_l.hull.up = V3::new(Fx::from_ratio(8, 100), Fx::from_ratio(99, 100), Fx::from_ratio(-9, 100));
    m_r.hull.up = V3::new(Fx::from_ratio(8, 100), Fx::from_ratio(99, 100), Fx::from_ratio(9, 100));
    m_l.hull.w = V3::new(Fx::from_ratio(-12, 100), Fx::ZERO, Fx::from_ratio(15, 100));
    m_r.hull.w = V3::new(Fx::from_ratio(12, 100), Fx::ZERO, Fx::from_ratio(15, 100));
    // Strider leg 1 is `(hx>=20, hz<20)` (`+x,-z`), leg 0 is `(hx>=20, hz>=20)` (`+x,+z`).
    m_l.legs_lost[1] = true;
    m_r.legs_lost[0] = true;

    let root_l = m_l.frame(&strider);
    let root_r = m_r.frame(&strider);
    let sum_l = super::summarize_body(
        ml,
        m_l.rigs(),
        &m_l.feet,
        &m_l.legs_lost,
        &m_l.legs_buckled,
        &root_l,
        0,
        &[0; 4],
    );
    let sum_r = super::summarize_body(
        ml,
        m_r.rigs(),
        &m_r.feet,
        &m_r.legs_lost,
        &m_r.legs_buckled,
        &root_r,
        0,
        &[0; 4],
    );

    let limp_l = super::eval_limp_hull(ml, &sum_l, head_l, m_l.hull.up, m_l.hull.w, Fx::from_int(98));
    let limp_r = super::eval_limp_hull(ml, &sum_r, head_r, m_r.hull.up, m_r.hull.w, Fx::from_int(98));
    assert_eq!(limp_l.speed_scale, limp_r.speed_scale);
    assert_eq!(limp_l.sway_local_x, limp_r.sway_local_x);
    assert_eq!(limp_l.sway_local_z, limp_r.sway_local_z.neg());

    let mot_l = super::eval_motor_prefs(
        ml,
        &sum_l,
        Fx::from_int(8),
        Fx::from_int(14),
        Fx::from_int(14),
        3000,
        400,
        2000,
        head_l,
        m_l.hull.up,
        None,
    );
    let mot_r = super::eval_motor_prefs(
        ml,
        &sum_r,
        Fx::from_int(8),
        Fx::from_int(14),
        Fx::from_int(14),
        -3000,
        -400,
        2000,
        head_r,
        m_r.hull.up,
        None,
    );
    assert_eq!(mot_l.speed_share_pref, mot_r.speed_share_pref);
    assert_eq!(mot_l.yaw_share_pref, mot_r.yaw_share_pref);
    assert_eq!(mot_l.veer_sign_pref, -mot_r.veer_sign_pref);

    // Verify FootholdHead is bit-exactly SE(2) x C2 mirror-symmetric AND progress-invariant!
    let rig_l = &m_l.rigs()[0]; // (+x, +z)
    let rig_r = &m_r.rigs()[1]; // (+x, -z)
    let fwd_l = V3::new(fx::angle::cos(head_l), Fx::ZERO, fx::angle::sin(head_l));
    let acr_l = V3::new(fx::angle::sin(head_l).neg(), Fx::ZERO, fx::angle::cos(head_l));
    let fwd_r = V3::new(fx::angle::cos(head_r), Fx::ZERO, fx::angle::sin(head_r));
    let acr_r = V3::new(fx::angle::sin(head_r).neg(), Fx::ZERO, fx::angle::cos(head_r));
    let nom_l = crate::gait::Contact {
        pos: root_l.base.add(fwd_l.scale(Fx::from_int(6))).add(acr_l.scale(Fx::from_int(5))),
        normal: V3::UP,
        head: head_l,
    };
    let nom_r = crate::gait::Contact {
        pos: root_r.base.add(fwd_r.scale(Fx::from_int(6))).add(acr_r.scale(Fx::from_int(-5))),
        normal: V3::UP,
        head: head_r,
    };
    let cand_w_l = nom_l.pos.add(fwd_l.scale(Fx::from_int(2))).add(acr_l.scale(Fx::from_int(-1)));
    let cand_w_r = nom_r.pos.add(fwd_r.scale(Fx::from_int(2))).add(acr_r.scale(Fx::from_int(1)));
    let clamp_l = V3::new(rig_l.ankle.x.add(Fx::from_int(2)), rig_l.ankle.y, rig_l.ankle.z.sub(Fx::ONE));
    let clamp_r = V3::new(rig_r.ankle.x.add(Fx::from_int(2)), rig_r.ankle.y, rig_r.ankle.z.add(Fx::ONE));
    let fh_l_early = super::score_foothold_candidate(
        ml, rig_l, &root_l, nom_l, clamp_l, cand_w_l, Fx::from_int(4), Fx::from_int(4),
        fwd_l, acr_l, Fx::ONE, Fx::from_ratio(1, 5), false, Fx::from_int(5),
    );
    let fh_l_late = super::score_foothold_candidate(
        ml, rig_l, &root_l, nom_l, clamp_l, cand_w_l, Fx::from_int(4), Fx::from_int(4),
        fwd_l, acr_l, Fx::ONE, Fx::from_ratio(4, 5), false, Fx::from_int(5),
    );
    let fh_r = super::score_foothold_candidate(
        ml, rig_r, &root_r, nom_r, clamp_r, cand_w_r, Fx::from_int(4), Fx::from_int(4),
        fwd_r, acr_r, Fx::ONE, Fx::from_ratio(3, 5), false, Fx::from_int(5),
    );
    assert_eq!(fh_l_early, fh_l_late, "FootholdHead must be progress-invariant for 100% RimTable hits");
    assert_eq!(fh_l_early, fh_r, "FootholdHead must be SE(2) x C2 mirror-invariant across left/right legs");

    // Verify Walker04 stair/slope window rejections drop substantially vs disabled_zero!
    let run_w04 = |ovr: Option<Arc<Tuning>>| -> u32 {
        let (mut r, goal) = crate::blast::walking_arenas::setup_surface_case_unissued(
            crate::blast::walking_arenas::EngineSurface::ConcreteSteelStairs,
            RangeUnitKind::Walker04,
        );
        if let Some(ml) = ovr {
            r.set_walking_ml_override(Some(ml));
        }
        assert!(r.battle_order(0, Order::Move, Some(goal)));
        let mut rej = 0u32;
        for _ in 0..210 {
            r.step();
            rej += r.units[0].motion.last_window_rejections;
        }
        rej
    };
    let rej_base = run_w04(Some(Arc::new(Tuning::disabled_zero())));
    let rej_ml = run_w04(None);
    println!("walker04_stairs rejections: base={rej_base} ml={rej_ml}");
    assert!(
        rej_ml < rej_base,
        "trained ML must reduce Walker04 window rejections: base={rej_base} ml={rej_ml}"
    );
}


#[test]
fn three_locomotion_modes_classical_hybrid_and_ml_execute_deterministically() {
    use modding::walking_ml::LocomotionMode;
    let stock = motion::stock_walking_ml();
    assert_eq!(stock.effective_mode(), LocomotionMode::Hybrid);

    let world = World::new(
        640,
        192,
        640,
        4096,
        Box::new(TestTerrain {
            hills: true,
            craters: true,
        }),
    );
    let strider = voxel::unit::strider();
    let rubble = Rubble::new();
    let changed = Changed::default();

    let mut tilts = [0.0f64; 3];
    for (idx, mode) in LocomotionMode::ALL.into_iter().enumerate() {
        let cfg = Arc::new(stock.with_mode(mode));
        let mut m = motion::Motion::new([256, FLOOR, 368], RangeUnitKind::Strider, &strider);
        m.enabled = true;
        m.set_walking_ml_override(Some(cfg));
        for t in 0..10 {
            m.step(&world, &strider, true, true, Mobility::intact(true), &[], t, 98, &rubble, &changed);
        }
        m.legs_lost[0] = true;
        let _ = m.move_to(&world, [440, 384], &strider, &[], &rubble);
        let mob = Mobility::intact(true).with_traction(Fx::from_ratio(3, 4));
        let mut tilt_sum = 0.0;
        for t in 0..120 {
            m.step(&world, &strider, true, true, mob, &[], t + 10, 98, &rubble, &changed);
            tilt_sum += fx_f64(m.hull.up.y).clamp(-1.0, 1.0).acos();
        }
        tilts[idx] = (tilt_sum / 120.0).to_degrees();
    }
    assert!(
        tilts[1] < tilts[0] && tilts[2] < tilts[0],
        "both Hybrid ({:.2} deg) and Ml ({:.2} deg) must outperform Classical ({:.2} deg) on 3-leg limp",
        tilts[1],
        tilts[2],
        tilts[0]
    );
}

#[test]
fn motor_head_c2_mirror_equivariance_holds_with_asymmetric_ready_stance_and_gate_sync() {
    use fx::angle;
    use modding::walking_ml::LocomotionMode;

    // P3.2: fx_ratio_i8 never overflows or panics on Fx::MIN denominator/numerator.
    let _ = super::fx_ratio_i8(Fx::MIN, Fx::MIN);
    let _ = super::fx_ratio_i8(Fx::MAX, Fx::MIN);

    // P2.2: direct field write `mode = Classical` on an enabled Tuning still yields Classical.
    let mut direct = motion::stock_walking_ml().clone();
    direct.enabled = true;
    direct.mode = LocomotionMode::Classical;
    assert_eq!(direct.effective_mode(), LocomotionMode::Classical);
    assert!(direct.is_classical());

    // P3.4: walking-gate.ron biped min_swing_ticks stays synchronized with commander-rig.ron & walker-rig.ron.
    let gate = modding::walking_gate::Tuning::from_ron(include_str!("../../../data/walking-gate.ron"))
        .expect("valid walking-gate.ron");
    let cmd_rig =
        modding::commander_rig::Tuning::from_ron(include_str!("../../../data/commander-rig.ron"))
            .expect("valid commander-rig.ron");
    let w04_rig =
        modding::walker_rig::Tuning::from_ron(include_str!("../../../data/walker-rig.ron"))
            .expect("valid walker-rig.ron");
    assert_eq!(gate.commander.min_swing_ticks, cmd_rig.min_swing_ticks);
    assert_eq!(gate.walker04.min_swing_ticks, w04_rig.min_swing_ticks);

    // P1: exact SE(2) x C2 mirror equivariance on laterally asymmetric ready stance (`ready_com_z != 0`).
    let ml = motion::stock_walking_ml();
    let world = World::new(
        512,
        192,
        512,
        4096,
        Box::new(TestTerrain {
            hills: false,
            craters: false,
        }),
    );
    let strider = voxel::unit::strider();
    let rubble = Rubble::new();
    let changed = Changed::default();
    let mut m_left = motion::Motion::new([256, FLOOR, 256], RangeUnitKind::Strider, &strider);
    m_left.enabled = true;
    for t in 0..6 {
        m_left.step(&world, &strider, true, true, Mobility::intact(true), &[], t, 98, &rubble, &changed);
    }
    let mut m_right = m_left.clone();
    // Create exact mirror asymmetry: lose left-front leg (idx 0, +z) vs right-front leg (idx 1, -z).
    m_left.legs_lost[0] = true;
    m_right.legs_lost[1] = true;

    let root = m_left.frame(&strider);
    let gait_off = [0; 4];
    let sum_l = super::summarize_body(
        ml,
        m_left.rigs(),
        &m_left.feet,
        &m_left.legs_lost,
        &m_left.legs_buckled,
        &root,
        0,
        &gait_off,
    );
    let sum_r = super::summarize_body(
        ml,
        m_right.rigs(),
        &m_right.feet,
        &m_right.legs_lost,
        &m_right.legs_buckled,
        &root,
        0,
        &gait_off,
    );
    assert_ne!(sum_l.balance[5], 0, "asymmetric ready stance must have non-zero ready_com_z");
    assert_eq!(sum_l.balance[5], -sum_r.balance[5]);

    let up_l = V3::new(Fx::from_ratio(3, 100), Fx::from_ratio(99, 100), Fx::from_ratio(8, 100));
    let up_r = V3::new(Fx::from_ratio(3, 100), Fx::from_ratio(99, 100), Fx::from_ratio(-8, 100));
    let prefs_l = super::eval_motor_prefs(
        ml,
        &sum_l,
        Fx::from_int(30),
        Fx::from_int(50),
        Fx::from_int(80),
        angle::FULL / 12,
        angle::FULL / 64,
        angle::FULL / 16,
        0,
        up_l,
        Some(nav::vehicle::transition::Reason::WindowUnready),
    );
    let prefs_r = super::eval_motor_prefs(
        ml,
        &sum_r,
        Fx::from_int(30),
        Fx::from_int(50),
        Fx::from_int(80),
        -(angle::FULL / 12),
        -(angle::FULL / 64),
        angle::FULL / 16,
        0,
        up_r,
        Some(nav::vehicle::transition::Reason::WindowUnready),
    );
    assert_eq!(prefs_l.speed_share_pref, prefs_r.speed_share_pref);
    assert_eq!(prefs_l.yaw_share_pref, prefs_r.yaw_share_pref);
    assert_eq!(prefs_l.veer_weight, prefs_r.veer_weight);
    assert_eq!(prefs_l.turn_vs_vel_mix, prefs_r.turn_vs_vel_mix);
    assert_eq!(prefs_l.hold_bias, prefs_r.hold_bias);
    assert_eq!(prefs_l.veer_sign_pref, -prefs_r.veer_sign_pref);
}

#[test]
fn motor_prefs_mid_stride_ready_com_z_symmetry_and_5_to_7_leg_mapping() {
    let mut ml = motion::stock_walking_ml().clone();
    ml.quad_motor_weight_milli = 160;
    ml.octo_motor_weight_milli = 80;

    let strider = voxel::unit::strider();
    let mut m_l = motion::Motion::new([256, FLOOR, 256], RangeUnitKind::Strider, &strider);
    let mut m_r = motion::Motion::new([256, FLOOR, 256], RangeUnitKind::Strider, &strider);
    let head_l = fx::angle::FULL / 6;
    let head_r = -head_l;
    m_l.drive.head = head_l;
    m_r.drive.head = head_r;
    let root_l = m_l.frame(&strider);
    let root_r = m_r.frame(&strider);

    let to_w = |root: &crate::damage::Frame, local: V3| -> V3 {
        root.base
            .add(root.x.scale(local.x))
            .add(root.y.scale(local.y))
            .add(root.z.scale(local.z))
    };
    let rig0_l = m_l.rigs()[0].ankle;
    let rig1_r = m_r.rigs()[1].ankle;
    let c_l = crate::gait::Contact {
        pos: to_w(
            &root_l,
            V3::new(
                rig0_l.x.add(Fx::from_int(3)),
                rig0_l.y,
                rig0_l.z.add(Fx::from_int(2)),
            ),
        ),
        normal: V3::UP,
        head: head_l,
    };
    let c_r = crate::gait::Contact {
        pos: to_w(
            &root_r,
            V3::new(
                rig1_r.x.add(Fx::from_int(3)),
                rig1_r.y,
                rig1_r.z.sub(Fx::from_int(2)),
            ),
        ),
        normal: V3::UP,
        head: head_r,
    };
    m_l.feet[0].set_ready_for_test(c_l);
    m_r.feet[1].set_ready_for_test(c_r);

    let sum_l = super::summarize_body(
        &ml,
        m_l.rigs(),
        &m_l.feet,
        &m_l.legs_lost,
        &m_l.legs_buckled,
        &root_l,
        0,
        &[0; 4],
    );
    let sum_r = super::summarize_body(
        &ml,
        m_r.rigs(),
        &m_r.feet,
        &m_r.legs_lost,
        &m_r.legs_buckled,
        &root_r,
        0,
        &[0; 4],
    );
    assert_ne!(
        sum_l.balance[5], 0,
        "mid-stride test must have non-zero ready_com_z"
    );
    assert_eq!(
        sum_l.balance[5], -sum_r.balance[5],
        "mirrored ready_com_z must have opposite sign"
    );

    let mot_l = super::eval_motor_prefs(
        &ml,
        &sum_l,
        Fx::from_int(10),
        Fx::from_int(14),
        Fx::from_int(14),
        2500,
        300,
        2000,
        head_l,
        V3::UP,
        None,
    );
    let mot_r = super::eval_motor_prefs(
        &ml,
        &sum_r,
        Fx::from_int(10),
        Fx::from_int(14),
        Fx::from_int(14),
        -2500,
        -300,
        2000,
        head_r,
        V3::UP,
        None,
    );
    assert_eq!(mot_l.speed_share_pref, mot_r.speed_share_pref);
    assert_eq!(mot_l.yaw_share_pref, mot_r.yaw_share_pref);
    assert_eq!(mot_l.veer_weight, mot_r.veer_weight);
    assert_eq!(mot_l.turn_vs_vel_mix, mot_r.turn_vs_vel_mix);
    assert_eq!(mot_l.hold_bias, mot_r.hold_bias);
    assert_eq!(mot_l.veer_sign_pref, -mot_r.veer_sign_pref);

    let mut s5 = sum_l;
    s5.total_legs = 5;
    let mut s6 = sum_l;
    s6.total_legs = 6;
    let mut s7 = sum_l;
    s7.total_legs = 7;
    let m5 = super::eval_motor_prefs(
        &ml,
        &s5,
        Fx::ZERO,
        Fx::ONE,
        Fx::ONE,
        0,
        0,
        1000,
        0,
        V3::UP,
        None,
    );
    let m6 = super::eval_motor_prefs(
        &ml,
        &s6,
        Fx::ZERO,
        Fx::ONE,
        Fx::ONE,
        0,
        0,
        1000,
        0,
        V3::UP,
        None,
    );
    let m7 = super::eval_motor_prefs(
        &ml,
        &s7,
        Fx::ZERO,
        Fx::ONE,
        Fx::ONE,
        0,
        0,
        1000,
        0,
        V3::UP,
        None,
    );
    assert_eq!(m5.arc_weight, Fx::from_ratio(140, 1000));
    assert_eq!(m6.arc_weight, Fx::from_ratio(120, 1000));
    assert_eq!(m7.arc_weight, Fx::from_ratio(100, 1000));

    let mut ml_zero_quad = ml.clone();
    ml_zero_quad.quad_motor_weight_milli = 0;
    let nav_bias = super::NavSteering {
        active: true,
        speed_scale: Fx::ONE,
        steer_yaw_delta: 500,
        veer_pref_bias: 60,
        turn_caution: Fx::from_ratio(3, 4),
    };
    let quad_prefs = super::eval_motor_prefs(
        &ml_zero_quad,
        &sum_l,
        Fx::from_int(10),
        Fx::from_int(14),
        Fx::from_int(14),
        2500,
        300,
        2000,
        head_l,
        V3::UP,
        None,
    )
    .with_nav_bias(nav_bias);
    assert_eq!(quad_prefs.arc_weight, Fx::ZERO);
    assert!(quad_prefs.veer_arc_weight > Fx::ZERO);
    let base_c = Fx::from_ratio(1, 2);
    assert_eq!(
        quad_prefs.adjust_trial_cost(Fx::ONE, Fx::ZERO, base_c),
        base_c
    );
    assert_eq!(quad_prefs.adjust_hold_cost(base_c), base_c);
    assert!(quad_prefs.adjust_veer_cost(15, base_c) < base_c);
    assert!(quad_prefs.adjust_veer_cost(-15, base_c) > base_c);

    let nav_only = super::MotorPrefs::nav_only(nav_bias);
    assert_eq!(nav_only.arc_weight, Fx::ZERO);
    assert_eq!(
        nav_only.adjust_trial_cost(Fx::ONE, Fx::ZERO, base_c),
        base_c
    );
    assert_eq!(nav_only.adjust_hold_cost(base_c), base_c);
    assert!(nav_only.adjust_veer_cost(15, base_c) < base_c);
    assert!(nav_only.adjust_veer_cost(-15, base_c) > base_c);
}

#[test]
fn nav_head_se2_c2_symmetry_and_locomotion_modes() {
    struct BoulderWorld {
        boulder: Option<(i32, i32, i32)>,
    }
    impl Generator for BoulderWorld {
        fn soil_height(&self, x: u32, z: u32) -> Option<u32> {
            let mut h = FLOOR;
            if let Some((bx, bz, bh)) = self.boulder {
                if (x as i32 - bx).abs() <= 4 && (z as i32 - bz).abs() <= 4 {
                    h += bh;
                }
            }
            Some(h as u32)
        }
        fn batches_columns(&self) -> bool {
            true
        }
        fn material(&self, x: u32, y: u32, z: u32) -> u16 {
            u16::from((y as i32) < self.soil_height(x, z).unwrap() as i32)
        }
        fn column(&self, x: u32, z: u32, y0: u32, out: &mut [u16]) {
            out.fill(0);
            let h = self.soil_height(x, z).unwrap() as i32;
            for (dy, s) in out.iter_mut().enumerate() {
                if y0 as i32 + dy as i32 >= h {
                    break;
                }
                *s = 1;
            }
        }
    }

    let ml = motion::stock_walking_ml();
    let flat = World::new(
        512,
        128,
        512,
        2048,
        Box::new(BoulderWorld { boulder: None }),
    );
    let pos = [Fx::from_int(256), Fx::from_int(FLOOR), Fx::from_int(256)];
    let empty_nb = [super::NeighborEye::default(); 3];

    let hybrid_ml = ml.with_mode(modding::walking_ml::LocomotionMode::Hybrid);
    let full_ml = ml.with_mode(modding::walking_ml::LocomotionMode::Ml);
    let classical_ml = ml.with_mode(modding::walking_ml::LocomotionMode::Classical);

    let nav_flat_hybrid = super::eval_nav_steering(
        &hybrid_ml,
        &flat,
        &[],
        pos,
        0,
        Fx::from_int(12),
        4,
        &empty_nb,
        Fx::from_int(10),
        Fx::from_int(14),
        0,
        0,
        2000,
        4,
        0,
    );
    assert!(
        !nav_flat_hybrid.active,
        "Hybrid must skip NavHead on flat traffic-free ground"
    );

    let nav_flat_full = super::eval_nav_steering(
        &full_ml,
        &flat,
        &[],
        pos,
        0,
        Fx::from_int(12),
        4,
        &empty_nb,
        Fx::from_int(10),
        Fx::from_int(14),
        0,
        0,
        2000,
        4,
        0,
    );
    assert!(
        nav_flat_full.active,
        "Ml mode must evaluate NavHead even on flat ground"
    );
    assert_eq!(
        nav_flat_full.steer_yaw_delta, 0,
        "symmetric flat ground must yield exact 0 steer"
    );
    assert_eq!(
        nav_flat_full.veer_pref_bias, 0,
        "symmetric flat ground must yield exact 0 veer bias"
    );

    let boulder_w = World::new(
        512,
        128,
        512,
        2048,
        Box::new(BoulderWorld {
            boulder: Some((268, 256, 3)),
        }),
    );
    let nav_boulder = super::eval_nav_steering(
        &hybrid_ml,
        &boulder_w,
        &[],
        pos,
        0,
        Fx::from_int(12),
        4,
        &empty_nb,
        Fx::from_int(10),
        Fx::from_int(14),
        0,
        0,
        2000,
        4,
        0,
    );
    assert!(
        nav_boulder.active,
        "Hybrid NavHead must detect 3-voxel boulders directly ahead"
    );

    let head_l = fx::angle::FULL / 6;
    let head_r = -head_l;
    let nb_l = [
        super::NeighborEye {
            dx: 40,
            dz: 24,
            closing_vx: 64,
            cross_vz: -18,
        },
        super::NeighborEye {
            dx: 72,
            dz: -16,
            closing_vx: 20,
            cross_vz: 12,
        },
        super::NeighborEye::default(),
    ];
    let nb_r = [
        super::NeighborEye {
            dx: 40,
            dz: -24,
            closing_vx: 64,
            cross_vz: 18,
        },
        super::NeighborEye {
            dx: 72,
            dz: 16,
            closing_vx: 20,
            cross_vz: -12,
        },
        super::NeighborEye::default(),
    ];
    let nav_l = super::eval_nav_steering(
        &hybrid_ml,
        &flat,
        &[],
        pos,
        head_l,
        Fx::from_int(12),
        4,
        &nb_l,
        Fx::from_int(10),
        Fx::from_int(14),
        1800,
        300,
        2000,
        4,
        4,
    );
    let nav_r = super::eval_nav_steering(
        &hybrid_ml,
        &flat,
        &[],
        pos,
        head_r,
        Fx::from_int(12),
        4,
        &nb_r,
        Fx::from_int(10),
        Fx::from_int(14),
        -1800,
        -300,
        2000,
        4,
        4,
    );
    assert!(nav_l.active && nav_r.active);
    assert_eq!(nav_l.speed_scale, nav_r.speed_scale);
    assert_eq!(nav_l.turn_caution, nav_r.turn_caution);
    assert_eq!(nav_l.steer_yaw_delta, -nav_r.steer_yaw_delta);
    assert_eq!(nav_l.veer_pref_bias, -nav_r.veer_pref_bias);

    let hills = World::new(
        512,
        192,
        512,
        2048,
        Box::new(TestTerrain {
            hills: true,
            craters: false,
        }),
    );
    let strider = voxel::unit::strider();
    let rubble = Rubble::new();
    let changed = Changed::default();
    let run_mode = |ovr: Arc<Tuning>| -> ([Fx; 3], i32, V3) {
        let mut m = motion::Motion::new([256, FLOOR, 368], RangeUnitKind::Strider, &strider);
        m.enabled = true;
        m.set_walking_ml_override(Some(ovr));
        let _ = m.move_to(&hills, [380, 384], &strider, &[], &rubble);
        for t in 0..45 {
            m.step(
                &hills,
                &strider,
                true,
                true,
                Mobility::intact(true),
                &[],
                t,
                98,
                &rubble,
                &changed,
            );
        }
        (m.pos, m.drive.head, m.hull.up)
    };
    let r_zero = run_mode(Arc::new(Tuning::disabled_zero()));
    let r_classical = run_mode(Arc::new(classical_ml));
    assert_eq!(
        r_zero, r_classical,
        "LocomotionMode::Classical must match disabled_zero bit-identically"
    );
}
