//! Builds four deterministic in-game `BlastRange` snapshots (`out/walking-ml-videos/fixtures/*.bin`)
//! for recording synchronized side-by-side gameplay videos (`blast --disable-walking-ml` vs `blast` ML `v4`):
//!   1. `01-commander-boulders.bin` — `Commander` weaving through rock pillars & jagged boulder outcrops
//!   2. `02-strider-limp-craters.bin` — `Strider` with genuinely severed front-left leg over craters & steps
//!   3. `03-walker04-hills-turn.bin` — Giant `Walker04` climbing terraced rock hill + sharp hairpin turn
//!   4. `04-spider-limp-hills.bin` — `Spider` with two severed right-rear legs climbing terraced hill & crater
#![forbid(unsafe_code)]

#[path = "../fixture.rs"]
mod fixture;

use fx::Fx;
use modding::range::{
    Patrol, RangeBlock, RangeMound, RangeRamp, RangeUnitDef, RangeUnitKind, MAX_RANGE_BLOCKS,
};
use modding::walking_ml::Tuning;
use sim_core::blast::{battle::Order, BlastRange};
use std::path::Path;
use std::sync::Arc;

const FLOOR: i32 = 16;

fn fx_f64(v: Fx) -> f64 {
    v.raw() as f64 / ((1u64 << 32) as f64)
}

fn base_layout(
    size: [u32; 3],
    unit_kind: RangeUnitKind,
    spawn: [i32; 3],
    patrol_pts: Vec<[i32; 2]>,
    blocks: Vec<RangeBlock>,
    ramps: Vec<RangeRamp>,
) -> modding::range::RangeLayout {
    assert!(
        blocks.len() <= MAX_RANGE_BLOCKS,
        "too many blocks: {} > {MAX_RANGE_BLOCKS}",
        blocks.len()
    );
    let mut layout =
        modding::range::RangeLayout::from_ron(include_str!("../../../../data/range-motion-yard.ron"))
            .expect("range-motion-yard.ron");
    layout.battle = true;
    layout.endless_battle = true;
    layout.gun_point = true;
    layout.gun_kind = RangeUnitKind::Tank;
    layout.gun = [size[0] as i32 - 80, FLOOR, size[2] as i32 - 80];
    layout.target = [size[0] as i32 - 96, FLOOR, 96];
    layout.size = size;
    layout.clear_min = [0, 0];
    layout.clear_max = [size[0] as i32, size[2] as i32];
    layout.shields.clear();
    layout.mounds.clear();
    layout.roads.clear();
    layout.initial_debris.clear();
    layout.zones.clear();
    layout.economy = None;
    layout.ready = None;
    layout.units = vec![RangeUnitDef {
        kind: unit_kind,
        at: spawn,
        allied: true,
        weapon: None,
    }];
    layout.unit_yaws.clear();
    layout.blocks = blocks;
    if let Some(c) = layout.course.as_mut() {
        c.min = [32, 32];
        c.max = [size[0] as i32 - 32, size[2] as i32 - 32];
        c.arrival = 16;
        c.ramps = ramps;
        let mut pts = patrol_pts;
        if pts.len() < 2 {
            pts.push([spawn[0], spawn[2]]);
        }
        c.patrols = vec![Patrol {
            unit: 0,
            points: pts,
        }];
    }
    layout
}

/// Thermally sever `leg_idx` through its shin segment so the lower leg genuinely melts and
/// detaches as 3D physics debris on the range while conserving matter (`balanced == true`).
fn sever_leg_thermally(r: &mut BlastRange, unit: usize, leg_idx: usize) {
    let shin = r.units[unit].body.legs[leg_idx].shin;
    let part = shin + 1;
    let cells: Vec<[u8; 3]> = {
        let b = &r.units[unit].body.segments[usize::from(shin)].body;
        let (nx, ny, nz) = (b.vol.nx, b.vol.ny, b.vol.nz);
        let mut out = Vec::new();
        if ny >= nx && ny >= nz {
            let cut_lo = (ny / 2).saturating_sub(1);
            let cut_hi = (cut_lo + 2).min(ny);
            for y in cut_lo..cut_hi {
                for z in 0..nz {
                    for x in 0..nx {
                        if b.vol.get(usize::from(x), usize::from(y), usize::from(z)) {
                            out.push([x, y, z]);
                        }
                    }
                }
            }
        } else {
            let cut_lo = (nx / 2).saturating_sub(1);
            let cut_hi = (cut_lo + 2).min(nx);
            for x in cut_lo..cut_hi {
                for z in 0..nz {
                    for y in 0..ny {
                        if b.vol.get(usize::from(x), usize::from(y), usize::from(z)) {
                            out.push([x, y, z]);
                        }
                    }
                }
            }
        }
        out
    };
    assert!(!cells.is_empty(), "empty shin cut for leg {leg_idx}");
    fixture::melt(r, unit, part, &cells);
}

fn verify_ab(save_path: &str, name: &str, ticks: u32, goal: [i32; 2]) {
    let bytes = std::fs::read(save_path).expect("read fixture");
    let run_one = |disable_ml: bool| -> (bool, u32, u32, u32, f64, [f64; 2]) {
        let mut r = BlastRange::restore(fixture::config(), &bytes).expect("restore fixture");
        if disable_ml {
            let zero = Arc::new(Tuning::disabled_zero());
            for u in &mut r.units {
                u.motion.set_walking_ml_override(Some(zero.clone()));
            }
        }
        let cruise = r.units[0].motion.speed.max(1) as f64;
        let cruise_step = cruise / (sim_core::TICKS_PER_SECOND as f64);
        let mut prev = [
            fx_f64(r.units[0].motion.pos[0]),
            fx_f64(r.units[0].motion.pos[2]),
        ];
        let mut stalls = 0u32;
        let mut rej = 0u32;
        let mut tilt_sum = 0.0f64;
        let mut tilt_n = 0u32;
        let mut reached = false;
        let mut arr_tick = ticks;
        for t in 0..ticks {
            r.step();
            let m = &r.units[0].motion;
            let cur = [fx_f64(m.pos[0]), fx_f64(m.pos[2])];
            let disp = ((cur[0] - prev[0]).powi(2) + (cur[1] - prev[1]).powi(2)).sqrt();
            prev = cur;
            let vel = fx_f64(m.drive.vel.abs());
            let gdist = ((cur[0] - goal[0] as f64).powi(2) + (cur[1] - goal[1] as f64).powi(2)).sqrt();
            rej += m.last_window_rejections;
            tilt_sum += fx_f64(m.hull.up.y).clamp(-1.0, 1.0).acos().to_degrees();
            tilt_n += 1;
            if gdist <= 24.0 {
                reached = true;
                arr_tick = t + 1;
                break;
            }
            if t >= 10 && (vel < cruise * 0.15 || disp < cruise_step * 0.10) {
                stalls += 1;
            }
        }
        assert!(fixture::balanced(&r), "matter unbalanced on {name}");
        (
            reached,
            arr_tick,
            stalls,
            rej,
            tilt_sum / (tilt_n.max(1) as f64),
            prev,
        )
    };
    let p = run_one(true);
    let m = run_one(false);
    println!(
        "SHOWCASE {name:<26} | ALGO: reach={:<3} arr={:>3} stall={:>3} rej={:>4} tilt={:>5.2}° end=[{:.0},{:.0}]  vs  ML v4: reach={:<3} arr={:>3} stall={:>3} rej={:>4} tilt={:>5.2}° end=[{:.0},{:.0}]",
        if p.0 { "yes" } else { "NO" },
        p.1,
        p.2,
        p.3,
        p.4,
        p.5[0],
        p.5[1],
        if m.0 { "yes" } else { "NO" },
        m.1,
        m.2,
        m.3,
        m.4,
        m.5[0],
        m.5[1],
    );
}

fn build_commander_boulders(out_dir: &Path) {
    let pad = 128;
    let spawn = [112 + pad, FLOOR, 208 + pad];
    let goal = [512 + pad, 264 + pad];
    let avoid = [[spawn[0], spawn[2]], goal];
    let near_avoid = |wx: i32, wz: i32, rad: i32| -> bool {
        avoid.iter().any(|p| {
            let dx = wx - p[0];
            let dz = wz - p[1];
            dx * dx + dz * dz < rad * rad
        })
    };

    let mut blocks = Vec::new();
    // Exact 4 impassable +18 rock pillars from `RockyBoulders` (`range_all_surfaces_walking_tests.rs`)
    for (lo, hi) in [
        ([220, 220], [230, 230]),
        ([386, 248], [398, 260]),
        ([296, 76], [306, 86]),
        ([312, 404], [324, 416]),
    ] {
        blocks.push(RangeBlock {
            min: [lo[0] + pad, FLOOR, lo[1] + pad],
            max: [hi[0] + pad, FLOOR + 18, hi[1] + pad],
            material: 6,
        });
    }

    // Scattered 1..4-voxel jagged rock outcrops on the 20x20 lattice along the corridor (`z in 140..330`)
    for gx in 8..=23i32 {
        for gz in 7..=16i32 {
            let x0 = gx * 20;
            let z0 = gz * 20;
            let hash = (gx as u32)
                .wrapping_mul(73856093)
                .wrapping_add((gz as u32).wrapping_mul(19349663));
            let cx = x0 + 6 + (hash % 8) as i32;
            let cz = z0 + 6 + ((hash >> 5) % 8) as i32;
            let (wx, wz) = (cx + pad, cz + pad);
            if near_avoid(wx, wz, 48) {
                continue;
            }
            match hash % 5 {
                0 => {
                    blocks.push(RangeBlock {
                        min: [wx - 4, FLOOR, wz - 4],
                        max: [wx + 5, FLOOR + 1, wz + 5],
                        material: 6,
                    });
                    blocks.push(RangeBlock {
                        min: [wx - 3, FLOOR + 1, wz - 3],
                        max: [wx + 4, FLOOR + 2, wz + 4],
                        material: 6,
                    });
                    blocks.push(RangeBlock {
                        min: [wx - 1, FLOOR + 2, wz - 1],
                        max: [wx + 2, FLOOR + 4, wz + 2],
                        material: 6,
                    });
                }
                1 => {
                    blocks.push(RangeBlock {
                        min: [wx - 3, FLOOR, wz - 3],
                        max: [wx + 4, FLOOR + 2, wz + 4],
                        material: 6,
                    });
                    blocks.push(RangeBlock {
                        min: [wx - 1, FLOOR + 2, wz - 1],
                        max: [wx + 2, FLOOR + 3, wz + 2],
                        material: 6,
                    });
                }
                2 => {
                    blocks.push(RangeBlock {
                        min: [wx - 4, FLOOR, wz - 4],
                        max: [wx + 5, FLOOR + 1, wz + 5],
                        material: 2,
                    });
                    blocks.push(RangeBlock {
                        min: [wx - 2, FLOOR + 1, wz - 2],
                        max: [wx + 3, FLOOR + 2, wz + 3],
                        material: 2,
                    });
                }
                3 => {
                    blocks.push(RangeBlock {
                        min: [wx - 2, FLOOR, wz - 2],
                        max: [wx + 3, FLOOR + 1, wz + 3],
                        material: 6,
                    });
                }
                _ => {}
            }
        }
    }

    let layout = base_layout(
        [896, 192, 896],
        RangeUnitKind::Commander,
        spawn,
        vec![goal],
        blocks,
        vec![],
    );
    let mut r = BlastRange::with_layout(fixture::config(), layout).expect("commander boulders");
    r.start_free_control().unwrap();
    for _ in 0..8 {
        r.step();
    }
    assert!(r.battle_order(0, Order::Move, Some(goal)));
    let path = out_dir.join("01-commander-boulders.bin");
    let _ = fixture::save(path.to_str().unwrap(), &r);
    verify_ab(path.to_str().unwrap(), "01-commander-boulders", 420, goal);
}

fn build_strider_limp_craters(out_dir: &Path) {
    let spawn = [220, FLOOR, 384];
    let goal = [540, 384];
    let mut blocks = Vec::new();
    // Low rock steps (1..2 voxels) so the 3-legged Strider works over uneven combat terrain
    for (i, x) in (280..=490).step_by(35).enumerate() {
        let z_off = if i % 2 == 0 { -10 } else { 10 };
        blocks.push(RangeBlock {
            min: [x, FLOOR, 366 + z_off],
            max: [x + 18, FLOOR + 2, 402 + z_off],
            material: 6,
        });
    }
    let layout = base_layout(
        [768, 192, 768],
        RangeUnitKind::Strider,
        spawn,
        vec![goal],
        blocks,
        vec![],
    );
    let mut r = BlastRange::with_layout(fixture::config(), layout).expect("strider limp craters");
    r.start_free_control().unwrap();
    for _ in 0..12 {
        r.step();
    }
    // Excavate two genuine blast craters with scattered 3D rubble ahead of Strider!
    for cpos in [[320, FLOOR, 378], [420, FLOOR, 390]] {
        assert!(r.scenario_charge(cpos, 750));
        for _ in 0..18 {
            r.step();
        }
    }
    // Thermally sever Strider's front-left leg (`leg 0`) so it drops onto the ground as 3D voxel debris!
    sever_leg_thermally(&mut r, 0, 0);
    for _ in 0..12 {
        r.step();
    }
    assert!(
        r.units[0].motion.legs_lost[0],
        "Strider leg 0 did not sever cleanly: {:?}",
        r.units[0].motion.legs_lost
    );
    assert!(r.battle_order(0, Order::Move, Some(goal)));
    let path = out_dir.join("02-strider-limp-craters.bin");
    let _ = fixture::save(path.to_str().unwrap(), &r);
    verify_ab(path.to_str().unwrap(), "02-strider-limp-craters", 220, goal);
}

/// Builds stepped diagonal rock terraces (`+2, +4, +6, +8` in `2`-voxel increments, never >2 per step)
/// plus uneven 1-voxel boulder ripples (`<= 220` `RangeBlock`s).
fn diagonal_terraced_hills_blocks(
    x_lo: i32,
    x_hi: i32,
    z_lo: i32,
    z_hi: i32,
    seed: i32,
    avoid: &[[i32; 2]],
) -> Vec<RangeBlock> {
    let mut blocks = Vec::new();
    let step = 12;
    let s = seed * 17;
    for x in (x_lo..x_hi).step_by(step as usize) {
        for z in (z_lo..z_hi).step_by(step as usize) {
            let cx = x + step / 2;
            let cz = z + step / 2;
            let min_d2 = avoid
                .iter()
                .map(|p| {
                    let dx = cx - p[0];
                    let dz = cz - p[1];
                    dx * dx + dz * dz
                })
                .min()
                .unwrap_or(i32::MAX);
            if min_d2 < 36 * 36 {
                continue;
            }
            let d1 = (2 * (cx - (330 + s % 19)) + (cz - 360)).abs();
            let h1 = ((10 - d1 / 9).max(0) / 2) * 2;
            let d2 = (2 * (cx - (430 - s % 23)) - (cz - 400)).abs();
            let h2 = ((11 - d2 / 10).max(0) / 2) * 2;
            let ripple = if ((cx + s) / 11 + (cz - s) / 13) % 5 == 0 {
                1
            } else {
                0
            };
            // Taper smoothly near `avoid` points so we never create a sudden >3-voxel step!
            let cap = if min_d2 < 52 * 52 {
                2
            } else if min_d2 < 68 * 68 {
                4
            } else {
                12
            };
            let dh = (h1.max(h2) + ripple).min(cap);
            if dh > 0 {
                blocks.push(RangeBlock {
                    min: [x, FLOOR, z],
                    max: [x + step, FLOOR + dh, z + step],
                    material: if dh >= 6 { 6 } else { 2 },
                });
            }
        }
    }
    blocks
}

fn build_walker04_hills_turn(out_dir: &Path) {
    let spawn = [240, FLOOR, 264];
    let goal = [656, 440];
    let blocks = diagonal_terraced_hills_blocks(312, 600, 280, 460, 3, &[
        [spawn[0], spawn[2]],
        goal,
    ]);
    let mut layout = base_layout(
        [896, 448, 896],
        RangeUnitKind::Walker04,
        spawn,
        vec![goal],
        blocks,
        vec![],
    );
    layout.mounds = vec![
        RangeMound {
            min: [316, FLOOR, 276],
            max: [468, FLOOR + 10, 420],
        },
        RangeMound {
            min: [444, FLOOR, 316],
            max: [604, FLOOR + 11, 456],
        },
    ];
    let mut r = BlastRange::with_layout(fixture::config(), layout).expect("walker04 hills turn");
    r.start_free_control().unwrap();
    assert!(r.battle_order(0, Order::Move, Some(goal)));
    let path = out_dir.join("03-walker04-hills-turn.bin");
    let _ = fixture::save(path.to_str().unwrap(), &r);
    verify_ab(path.to_str().unwrap(), "03-walker04-hills-turn", 260, goal);
}

fn build_spider_limp_hills(out_dir: &Path) {
    let spawn = [208, FLOOR, 376];
    let goal = [496, 404];
    let blocks = diagonal_terraced_hills_blocks(288, 468, 320, 468, 5, &[
        [spawn[0], spawn[2]],
        goal,
    ]);
    let mut layout = base_layout(
        [768, 192, 768],
        RangeUnitKind::Spider,
        spawn,
        vec![goal],
        blocks,
        vec![],
    );
    layout.mounds = vec![RangeMound {
        min: [296, FLOOR, 324],
        max: [448, FLOOR + 9, 460],
    }];
    let mut r = BlastRange::with_layout(fixture::config(), layout).expect("spider limp hills");
    r.start_free_control().unwrap();
    for _ in 0..12 {
        r.step();
    }
    assert!(r.scenario_charge([435, FLOOR, 392], 700));
    for _ in 0..18 {
        r.step();
    }
    // Sever two adjacent right-flank legs (`5` and `7`) into 3D voxel debris!
    sever_leg_thermally(&mut r, 0, 5);
    sever_leg_thermally(&mut r, 0, 7);
    for _ in 0..12 {
        r.step();
    }
    assert!(
        r.units[0].motion.legs_lost[5] && r.units[0].motion.legs_lost[7],
        "Spider legs 5 & 7 did not sever cleanly: {:?}",
        r.units[0].motion.legs_lost
    );
    assert!(r.battle_order(0, Order::Move, Some(goal)));
    let path = out_dir.join("04-spider-limp-hills.bin");
    let _ = fixture::save(path.to_str().unwrap(), &r);
    verify_ab(path.to_str().unwrap(), "04-spider-limp-hills", 340, goal);
}

fn main() {
    let out_dir = Path::new("out/walking-ml-videos/fixtures");
    std::fs::create_dir_all(out_dir).expect("create fixture dir");
    build_commander_boulders(out_dir);
    build_strider_limp_craters(out_dir);
    build_walker04_hills_turn(out_dir);
    build_spider_limp_hills(out_dir);
}
