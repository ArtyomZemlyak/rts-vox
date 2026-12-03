//! Pure-Rust deterministic rollout worker & benchmark for Locomotion `v5` (`L2` exteroceptive
//! terrain + multi-walker traffic eyes `NavHead: 32->20->4`, plus `4/8`-leg `MotorHead`).
//!
//! Modes:
//! - `--serve` : Stdin/stdout batch rollout server for `scripts/train_walking_v5.py` (`PyTorch QAT + sep-CMA-ES`).
//! - `--benchmark <ron_path> <report_csv>` : 3-way A/B/C comparison (`Classical` vs `v4` vs `v5`)
//!   across multi-walker bridges/squads/crossings, boulder slaloms, and unseen holdout arenas.

use fx::Fx;
use modding::range::{RangeBlock, RangeLayout, RangeMound, RangeUnitDef, RangeUnitKind};
use modding::walking_ml::{
    LocomotionMode, Tuning, MAX_BIAS, MOTOR_HID, MOTOR_IN, MOTOR_OUT, NAV_HID, NAV_IN, NAV_OUT,
};
use rayon::prelude::*;
use sim_core::{
    blast::{
        battle::{commands::Command, Order},
        BlastRange,
    },
    range_replay::Tape,
};
use std::fs;
use std::io::{self, BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn write_atomic_ron(path: &Path, ron_text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let staging = path.with_added_extension(format!("partial.{}", std::process::id()));
    write_atomic(path, &staging, ron_text.as_bytes(), true)
}

fn write_atomic(path: &Path, staging: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    let mut file = if replace {
        fs::File::create(staging)?
    } else {
        // Claim the ordinal through rename, including when another worker shares the directory.
        fs::File::create_new(staging)?
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| {
        if !replace && path.try_exists()? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "attempt already exists",
            ));
        }
        for retry in 0..=5 {
            match fs::rename(staging, path) {
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied && retry < 5 => {
                    std::thread::sleep(std::time::Duration::from_millis(40));
                }
                result => return result,
            }
        }
        unreachable!()
    });
    if result.is_err() {
        let _ = fs::remove_file(staging);
    }
    result
}

const ATTEMPT_LIMIT: usize = 300;

struct Attempts {
    directory: PathBuf,
    every: u64,
    ordinal: u64,
}

impl Attempts {
    fn open(watch_every: Option<&str>) -> io::Result<Option<Self>> {
        let Some(directory) = std::env::var_os("RTS_ML_ATTEMPT_DIR").filter(|p| !p.is_empty())
        else {
            return Ok(None);
        };
        let every = watch_every
            .map(str::to_owned)
            .or_else(|| std::env::var("RTS_ML_ATTEMPT_EVERY").ok())
            .as_deref()
            .unwrap_or("10")
            .parse::<u64>()
            .map_err(io::Error::other)?;
        if every == 0 {
            return Ok(None);
        }
        Self::new(PathBuf::from(directory), every).map(Some)
    }

    fn new(directory: PathBuf, every: u64) -> io::Result<Self> {
        fs::create_dir_all(&directory)?;
        let files = Self::files(&directory)?;
        let ordinal = files.iter().map(|(ordinal, _)| *ordinal).max().unwrap_or(0);
        Self::prune(files)?;
        Ok(Self {
            directory,
            every,
            ordinal,
        })
    }

    fn files(directory: &Path) -> io::Result<Vec<(u64, PathBuf)>> {
        let mut files = Vec::new();
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(digits) = name
                .to_str()
                .and_then(|s| s.strip_prefix("attempt-"))
                .and_then(|s| s.strip_suffix(".rtsr"))
            {
                if digits.len() >= 8 && digits.bytes().all(|b| b.is_ascii_digit()) {
                    if let Ok(ordinal) = digits.parse::<u64>() {
                        if entry.file_type()?.is_file() {
                            files.push((ordinal, entry.path()));
                        }
                    }
                }
            }
        }
        Ok(files)
    }

    fn prune(mut files: Vec<(u64, PathBuf)>) -> io::Result<()> {
        let mut excess = files.len().saturating_sub(ATTEMPT_LIMIT);
        if excess == 0 {
            return Ok(());
        }
        files.sort_unstable_by_key(|(ordinal, _)| *ordinal);
        let newest = files.last().map(|(ordinal, _)| *ordinal);
        let mut blocked = None;
        for (ordinal, path) in files {
            if ordinal == 1 || Some(ordinal) == newest {
                continue;
            }
            match fs::remove_file(path) {
                Ok(()) => excess -= 1,
                Err(e) if e.kind() == io::ErrorKind::NotFound => excess -= 1,
                // A reader may hold an old attempt open with delete sharing disabled.
                Err(e) => blocked = Some(e),
            }
            if excess == 0 {
                return Ok(());
            }
        }
        Err(blocked.unwrap_or_else(|| io::Error::other("could not prune walking attempts")))
    }

    fn batch(&mut self, pop: usize) -> impl Iterator<Item = (usize, u64)> {
        let start = self.ordinal;
        let every = self.every;
        self.ordinal += pop as u64;
        (0..pop).filter_map(move |candidate| {
            let ordinal = start + candidate as u64 + 1;
            (ordinal == 1 || ordinal % every == 0).then_some((candidate, ordinal))
        })
    }

    fn publish(&self, ordinal: u64, bytes: &[u8]) -> io::Result<()> {
        let path = self.directory.join(format!("attempt-{ordinal:08}.rtsr"));
        let staging = path.with_added_extension(format!("partial.{}", std::process::id()));
        write_atomic(&path, &staging, bytes, false)?;
        if let Err(e) = Self::files(&self.directory).and_then(Self::prune) {
            eprintln!("walking attempt retention: {e}");
        }
        Ok(())
    }
}

fn verify_tape(tape: &Tape) -> io::Result<Vec<u8>> {
    let bytes = tape.encode();
    verify_tape_bytes(&bytes)?;
    Ok(bytes)
}

fn verify_tape_bytes(bytes: &[u8]) -> io::Result<()> {
    let tape = Tape::decode(bytes).ok_or_else(|| io::Error::other("invalid attempt tape"))?;
    let mut replay = BlastRange::restore(tape.config, &tape.snapshot)
        .ok_or_else(|| io::Error::other("cannot restore attempt snapshot"))?;
    for record in &tape.records {
        while replay.tick < record.assigned_tick {
            replay.step();
        }
        if replay.execute_command(record.command) != record.outcome {
            return Err(io::Error::other(format!(
                "command outcome mismatch at {}",
                replay.tick
            )));
        }
    }
    while replay.tick < tape.end {
        replay.step();
    }
    let actual = replay.state_hash();
    if actual != tape.end_hash {
        return Err(io::Error::other(format!(
            "attempt end hash mismatch: {actual:016x} != {:016x}",
            tape.end_hash
        )));
    }
    Ok(())
}

const FLOOR: i32 = 16;

fn fx_f64(v: Fx) -> f64 {
    v.raw() as f64 / ((1u64 << 32) as f64)
}

fn config() -> modding::explosion::ExplosionConfig {
    let mut c =
        modding::explosion::ExplosionConfig::from_ron(include_str!("../../../../data/explosion.ron"))
            .expect("explosion.ron");
    c.energy = 1800;
    c
}

fn base_layout(
    size: [u32; 3],
    units: Vec<RangeUnitDef>,
    blocks: Vec<RangeBlock>,
    mounds: Vec<RangeMound>,
) -> RangeLayout {
    let mut l =
        RangeLayout::from_ron(include_str!("../../../../data/range-motion-yard.ron")).unwrap();
    l.battle = true;
    l.endless_battle = true;
    l.gun_point = true;
    l.gun_kind = RangeUnitKind::Tank;
    l.gun = [size[0] as i32 - 64, FLOOR, size[2] as i32 - 64];
    l.target = [size[0] as i32 - 96, FLOOR, 96];
    l.size = size;
    l.clear_min = [0, 0];
    l.clear_max = [size[0] as i32, size[2] as i32];
    l.shields.clear();
    l.roads.clear();
    l.initial_debris.clear();
    l.zones.clear();
    l.economy = None;
    l.ready = None;
    l.unit_yaws.clear();
    l.units = units;
    l.blocks = blocks;
    l.mounds = mounds;
    if let Some(c) = l.course.as_mut() {
        c.min = [32, 32];
        c.max = [size[0] as i32 - 32, size[2] as i32 - 32];
        c.ramps.clear();
        c.patrols.clear();
    }
    l
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Split {
    TrainTraffic,
    TrainEyes,
    Holdout,
}

struct Arena {
    name: &'static str,
    split: Split,
    snapshot: Vec<u8>,
    goals: Vec<[i32; 2]>,
    ticks: u32,
    sever_unit0_leg: Option<usize>,
}

#[derive(Clone, Default)]
struct ArenaMetrics {
    score: f64,
    reached: u32,
    total_units: u32,
    unit_reached: Vec<bool>,
    radius_entry_ticks: Vec<Option<u32>>,
    order_completed_ticks: Vec<Option<u32>>,
    group_completed: bool,
    mean_arrival: f64,
    stalls: u32,
    rejections: u32,
    contacts: u32,
    mean_tilt_deg: f64,
}

fn boulder_blocks(
    pad: i32,
    avoid: &[[i32; 2]],
    seed: u32,
    pillars: &[([i32; 2], [i32; 2])],
) -> Vec<RangeBlock> {
    let mut blocks = Vec::new();
    for &(lo, hi) in pillars {
        blocks.push(RangeBlock {
            min: [lo[0] + pad, FLOOR, lo[1] + pad],
            max: [hi[0] + pad, FLOOR + 18, hi[1] + pad],
            material: 6,
        });
    }
    for gx in 8..=23i32 {
        for gz in 8..=15i32 {
            let hash = (gx as u32)
                .wrapping_mul(73856093)
                .wrapping_add((gz as u32).wrapping_mul(19349663))
                .wrapping_add(seed.wrapping_mul(83492791));
            let wx = gx * 20 + 6 + (hash % 8) as i32 + pad;
            let wz = gz * 20 + 6 + ((hash >> 5) % 8) as i32 + pad;
            if avoid.iter().any(|p| {
                let dx = wx - p[0];
                let dz = wz - p[1];
                dx * dx + dz * dz < 116 * 116
            }) {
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
                        min: [wx - 2, FLOOR + 1, wz - 2],
                        max: [wx + 3, FLOOR + 3, wz + 3],
                        material: 6,
                    });
                }
                1 => {
                    blocks.push(RangeBlock {
                        min: [wx - 3, FLOOR, wz - 3],
                        max: [wx + 4, FLOOR + 2, wz + 4],
                        material: 6,
                    });
                }
                2 => {
                    blocks.push(RangeBlock {
                        min: [wx - 3, FLOOR, wz - 3],
                        max: [wx + 4, FLOOR + 1, wz + 4],
                        material: 2,
                    });
                }
                _ => {}
            }
        }
    }
    blocks
}

fn narrow_bridge_blocks(size: [u32; 3], z_mid: i32, half_gap: i32) -> Vec<RangeBlock> {
    // Two rock canyon walls squeezing traffic through a narrow `2 * half_gap` bridge corridor
    // centered at `z_mid` across `x in [270..490]`.
    vec![
        RangeBlock {
            min: [270, FLOOR, 64],
            max: [490, FLOOR + 20, z_mid - half_gap],
            material: 6,
        },
        RangeBlock {
            min: [270, FLOOR, z_mid + half_gap],
            max: [490, FLOOR + 20, size[2] as i32 - 64],
            material: 6,
        },
        // Low bumpy stone curb inside the bridge so both terrain + traffic eyes fire
        RangeBlock {
            min: [345, FLOOR, z_mid - 14],
            max: [365, FLOOR + 2, z_mid + 14],
            material: 2,
        },
        RangeBlock {
            min: [405, FLOOR, z_mid - 12],
            max: [425, FLOOR + 2, z_mid + 12],
            material: 2,
        },
    ]
}

fn build_snapshot(
    name: &str,
    layout: RangeLayout,
    goals: &[[i32; 2]],
    craters: &[[i32; 3]],
) -> Vec<u8> {
    let mut r = build_range(name, layout, craters);
    order_goals(&mut r, goals);
    r.snapshot()
}

fn build_range(name: &str, layout: RangeLayout, craters: &[[i32; 3]]) -> BlastRange {
    let mut r = BlastRange::with_layout(config(), layout)
        .unwrap_or_else(|e| panic!("build v5 arena {name}: {e}"));
    assert!(r.set_navigation_workers(1));
    assert!(r.set_physics_workers(1));
    r.start_free_control().unwrap();
    for &cpos in craters {
        assert!(r.scenario_charge(cpos, 750));
        for _ in 0..14 {
            r.step();
        }
    }
    r
}

fn order_goals(range: &mut BlastRange, goals: &[[i32; 2]]) {
    for (actor, &goal) in goals.iter().enumerate() {
        assert!(range
            .execute_command(Command::Order {
                actor,
                order: Order::Move,
                destination: Some(goal),
            })
            .accepted());
    }
}

// Train Traffic: 2v2 Striders head-on across narrow bridge.
fn strider_bridge(watch_start: Option<&mut Vec<u8>>) -> Arena {
    let size = [768, 192, 768];
    let units = vec![
        RangeUnitDef {
            kind: RangeUnitKind::Strider,
            at: [144, FLOOR, 336],
            allied: true,
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::Strider,
            at: [212, FLOOR, 432],
            allied: true,
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::Strider,
            at: [556, FLOOR, 336],
            allied: true,
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::Strider,
            at: [624, FLOOR, 432],
            allied: true,
            weapon: None,
        },
    ];
    let goals = vec![[588, 368], [588, 402], [176, 368], [176, 402]];
    let layout = base_layout(size, units, narrow_bridge_blocks(size, 384, 52), vec![]);
    let mut range = build_range("traffic_bridge_2v2_striders", layout, &[]);
    if let Some(snapshot) = watch_start {
        *snapshot = range.snapshot();
    }
    order_goals(&mut range, &goals);
    Arena {
        name: "traffic_bridge_2v2_striders",
        split: Split::TrainTraffic,
        snapshot: range.snapshot(),
        goals,
        ticks: 210,
        sever_unit0_leg: None,
    }
}

fn build_arenas(watch_start: Option<&mut Vec<u8>>) -> Vec<Arena> {
    let mut out = vec![strider_bridge(watch_start)];

    // 2. Train Traffic: 2v2 Commanders head-on across narrow causeway
    {
        let size = [896, 192, 896];
        let units = vec![
            RangeUnitDef { kind: RangeUnitKind::Commander, at: [120, FLOOR, 340], allied: true, weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Commander, at: [220, FLOOR, 500], allied: true, weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Commander, at: [660, FLOOR, 340], allied: true, weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Commander, at: [760, FLOOR, 500], allied: true, weapon: None },
        ];
        let goals = vec![[690, 400], [690, 444], [170, 400], [170, 444]];
        let layout = base_layout(size, units, narrow_bridge_blocks(size, 420, 76), vec![]);
        out.push(Arena {
            name: "traffic_bridge_2v2_commanders",
            split: Split::TrainTraffic,
            snapshot: build_snapshot("traffic_bridge_2v2_commanders", layout, &goals, &[]),
            goals,
            ticks: 440,
            sever_unit0_leg: None,
        });
    }

    // 3. Train Traffic: Mixed 4-walker squad overtaking column in rocky canyon
    {
        let size = [896, 192, 896];
        let units = vec![
            RangeUnitDef { kind: RangeUnitKind::Commander, at: [232, FLOOR, 420], allied: true, weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Strider, at: [132, FLOOR, 360], allied: true, weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Strider, at: [132, FLOOR, 480], allied: true, weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Spider, at: [136, FLOOR, 232], allied: true, weapon: None },
        ];
        let goals = vec![[680, 420], [720, 400], [720, 440], [650, 464]];
        let layout = base_layout(size, units, narrow_bridge_blocks(size, 420, 78), vec![]);
        out.push(Arena {
            name: "traffic_squad_overtake_mixed",
            split: Split::TrainTraffic,
            snapshot: build_snapshot("traffic_squad_overtake_mixed", layout, &goals, &[]),
            goals,
            ticks: 320,
            sever_unit0_leg: None,
        });
    }

    // 4. Train Traffic: 4-way 90-deg intersection (2 Spider + 2 Strider)
    {
        let size = [768, 192, 768];
        let units = vec![
            RangeUnitDef { kind: RangeUnitKind::Strider, at: [190, FLOOR, 384], allied: true, weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Strider, at: [576, FLOOR, 384], allied: true, weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Spider, at: [384, FLOOR, 190], allied: true, weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Spider, at: [384, FLOOR, 576], allied: true, weapon: None },
        ];
        let goals = vec![[576, 384], [190, 384], [384, 576], [384, 190]];
        let mounds = vec![RangeMound {
            min: [316, FLOOR, 316],
            max: [452, FLOOR + 6, 452],
        }];
        let layout = base_layout(size, units, vec![], mounds);
        out.push(Arena {
            name: "traffic_crossing_4way",
            split: Split::TrainTraffic,
            snapshot: build_snapshot("traffic_crossing_4way", layout, &goals, &[]),
            goals,
            ticks: 290,
            sever_unit0_leg: None,
        });
    }

    // 5. Train Eyes: Commander weaving dense boulders & rock pillars
    {
        let pad = 128;
        let spawn = [112 + pad, FLOOR, 208 + pad];
        let goal = [512 + pad, 264 + pad];
        let blocks = boulder_blocks(
            pad,
            &[[spawn[0], spawn[2]], goal],
            0,
            &[
                ([220, 220], [230, 230]),
                ([386, 248], [398, 260]),
                ([296, 76], [306, 86]),
                ([312, 404], [324, 416]),
            ],
        );
        let units = vec![RangeUnitDef { kind: RangeUnitKind::Commander, at: spawn, allied: true, weapon: None }];
        let layout = base_layout([896, 192, 896], units, blocks, vec![]);
        out.push(Arena {
            name: "eyes_commander_boulders",
            split: Split::TrainEyes,
            snapshot: build_snapshot("eyes_commander_boulders", layout, &[goal], &[]),
            goals: vec![goal],
            ticks: 410,
            sever_unit0_leg: None,
        });
    }

    // 6. Train Eyes: Strider (4-leg) boulder slalom + craters (`quad_motor` + `L2` eyes)
    {
        let pad = 128;
        let spawn = [112 + pad, FLOOR, 224 + pad];
        let goal = [520 + pad, 248 + pad];
        let blocks = boulder_blocks(
            pad,
            &[[spawn[0], spawn[2]], goal],
            7,
            &[
                ([224, 214], [240, 234]),
                ([320, 240], [336, 260]),
                ([410, 218], [426, 238]),
            ],
        );
        let units = vec![RangeUnitDef { kind: RangeUnitKind::Strider, at: spawn, allied: true, weapon: None }];
        let layout = base_layout([896, 192, 896], units, blocks, vec![]);
        out.push(Arena {
            name: "eyes_strider_boulder_slalom",
            split: Split::TrainEyes,
            snapshot: build_snapshot("eyes_strider_boulder_slalom", layout, &[goal], &[[300 + pad, FLOOR, 232 + pad]]),
            goals: vec![goal],
            ticks: 210,
            sever_unit0_leg: None,
        });
    }

    // 7. Train Eyes: Spider (8-leg) hills + boulder field (`octo_motor` + `L2` eyes)
    {
        let pad = 128;
        let spawn = [112 + pad, FLOOR, 232 + pad];
        let goal = [520 + pad, 264 + pad];
        let blocks = boulder_blocks(
            pad,
            &[[spawn[0], spawn[2]], goal],
            13,
            &[
                ([240, 220], [256, 236]),
                ([368, 252], [384, 268]),
            ],
        );
        let mounds = vec![RangeMound {
            min: [248 + pad, FLOOR, 176 + pad],
            max: [430 + pad, FLOOR + 8, 320 + pad],
        }];
        let units = vec![RangeUnitDef { kind: RangeUnitKind::Spider, at: spawn, allied: true, weapon: None }];
        let layout = base_layout([896, 192, 896], units, blocks, mounds);
        out.push(Arena {
            name: "eyes_spider_hills_boulders",
            split: Split::TrainEyes,
            snapshot: build_snapshot("eyes_spider_hills_boulders", layout, &[goal], &[]),
            goals: vec![goal],
            ticks: 350,
            sever_unit0_leg: None,
        });
    }

    // 8. Train Eyes: Walker04 diagonal terraced mounds & rocks
    {
        let spawn = [224, FLOOR, 240];
        let goal = [656, 440];
        let blocks = boulder_blocks(
            128,
            &[[spawn[0], spawn[2]], goal],
            21,
            &[],
        );
        let mounds = vec![
            RangeMound { min: [340, FLOOR, 290], max: [484, FLOOR + 9, 434] },
            RangeMound { min: [452, FLOOR, 326], max: [604, FLOOR + 10, 466] },
        ];
        let units = vec![RangeUnitDef { kind: RangeUnitKind::Walker04, at: spawn, allied: true, weapon: None }];
        let layout = base_layout([896, 448, 896], units, blocks, mounds);
        out.push(Arena {
            name: "eyes_walker04_hills",
            split: Split::TrainEyes,
            snapshot: build_snapshot("eyes_walker04_hills", layout, &[goal], &[]),
            goals: vec![goal],
            ticks: 240,
            sever_unit0_leg: None,
        });
    }

    // 9. HOLDOUT: Unseen mixed 2v2 bridge (Commander + Strider vs Commander + Strider)
    {
        let size = [896, 192, 896];
        let units = vec![
            RangeUnitDef { kind: RangeUnitKind::Commander, at: [132, FLOOR, 344], allied: true, weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Strider, at: [216, FLOOR, 492], allied: true, weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Strider, at: [660, FLOOR, 344], allied: true, weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Commander, at: [748, FLOOR, 492], allied: true, weapon: None },
        ];
        let goals = vec![[690, 400], [690, 444], [170, 400], [170, 444]];
        let layout = base_layout(size, units, narrow_bridge_blocks(size, 420, 70), vec![]);
        out.push(Arena {
            name: "holdout_bridge_2v2_mixed",
            split: Split::Holdout,
            snapshot: build_snapshot("holdout_bridge_2v2_mixed", layout, &goals, &[]),
            goals,
            ticks: 440,
            sever_unit0_leg: None,
        });
    }

    // 10. HOLDOUT: Unseen Strider boulder maze + crater
    {
        let pad = 128;
        let spawn = [112 + pad, FLOOR, 240 + pad];
        let goal = [520 + pad, 224 + pad];
        let blocks = boulder_blocks(
            pad,
            &[[spawn[0], spawn[2]], goal],
            47,
            &[
                ([250, 224], [266, 240]),
                ([360, 212], [376, 228]),
                ([436, 232], [452, 248]),
            ],
        );
        let units = vec![RangeUnitDef { kind: RangeUnitKind::Strider, at: spawn, allied: true, weapon: None }];
        let layout = base_layout([896, 192, 896], units, blocks, vec![]);
        out.push(Arena {
            name: "holdout_strider_boulder_maze",
            split: Split::Holdout,
            snapshot: build_snapshot("holdout_strider_boulder_maze", layout, &[goal], &[[316 + pad, FLOOR, 232 + pad]]),
            goals: vec![goal],
            ticks: 210,
            sever_unit0_leg: None,
        });
    }

    // 11. HOLDOUT: Unseen 3-legged Strider over craters (must keep v4 limp dominance!)
    {
        let spawn = [220, FLOOR, 384];
        let goal = [540, 384];
        let units = vec![RangeUnitDef { kind: RangeUnitKind::Strider, at: spawn, allied: true, weapon: None }];
        let layout = base_layout([768, 192, 768], units, vec![], vec![]);
        out.push(Arena {
            name: "holdout_strider_3leg_craters",
            split: Split::Holdout,
            snapshot: build_snapshot(
                "holdout_strider_3leg_craters",
                layout,
                &[goal],
                &[[320, FLOOR, 378], [420, FLOOR, 390]],
            ),
            goals: vec![goal],
            ticks: 130,
            sever_unit0_leg: Some(0),
        });
    }

    out
}

fn eval_arena(arena: &Arena, ml: Arc<Tuning>) -> ArenaMetrics {
    let mut r = restore_arena(arena, ml);
    evaluate_arena(arena, &mut r)
}

fn restore_arena(arena: &Arena, ml: Arc<Tuning>) -> BlastRange {
    let mut r = BlastRange::restore(config(), &arena.snapshot).expect("restore arena");
    assert!(r.set_navigation_workers(1));
    assert!(r.set_physics_workers(1));
    if let Some(leg_idx) = arena.sever_unit0_leg {
        r.units[0].motion.legs_lost[leg_idx] = true;
    }
    for u in &mut r.units {
        u.motion.set_walking_ml_override(Some(ml.clone()));
    }
    r
}

fn record_arena(arena: &Arena, before_orders: &[u8], ml: Arc<Tuning>) -> (Tape, ArenaMetrics) {
    assert!(arena.sever_unit0_leg.is_none());
    let mut r = BlastRange::restore(config(), before_orders).expect("restore watch arena");
    assert!(r.set_navigation_workers(1));
    assert!(r.set_physics_workers(1));
    r.set_walking_ml_override(Some(ml));
    let snapshot = r.snapshot();
    let start = r.tick;
    r.start_command_capture(arena.goals.len())
        .expect("capture navigation orders");
    order_goals(&mut r, &arena.goals);
    let metrics = evaluate_arena(arena, &mut r);
    let trace = r.finish_command_capture().expect("navigation orders");
    (
        Tape {
            snapshot,
            config: r.config,
            start,
            end: r.tick,
            records: trace.records,
            end_hash: r.state_hash(),
        },
        metrics,
    )
}

fn evaluate_arena(arena: &Arena, r: &mut BlastRange) -> ArenaMetrics {
    let n = arena.goals.len();
    let mut prev: Vec<[f64; 2]> = r.units[..n]
        .iter()
        .map(|u| [fx_f64(u.motion.pos[0]), fx_f64(u.motion.pos[2])])
        .collect();
    let start = prev.clone();
    let mut reached = vec![false; n];
    let mut radius_entry_ticks = vec![None; n];
    let mut order_completed_ticks = vec![None; n];
    let mut arrival = vec![arena.ticks; n];
    let mut stalls = 0u32;
    let mut rejections = 0u32;
    let mut contacts = 0u32;
    let mut tilt_sum = 0.0f64;
    let mut tilt_n = 0u32;

    for t in 0..arena.ticks {
        r.step();
        let mut all_done = true;
        for i in 0..n {
            let m = &r.units[i].motion;
            let verdict = sim_core::blast::walking_arenas::evaluate_unit_arrival(m, arena.goals[i]);
            if verdict.within_goal_radius && radius_entry_ticks[i].is_none() {
                radius_entry_ticks[i] = Some(t + 1);
            }
            if verdict.order_completed && order_completed_ticks[i].is_none() {
                order_completed_ticks[i] = Some(t + 1);
            }
            // Freeze `prev[i]` and stop accruing stalls once participant `i` has arrived,
            // so `progress` and `arrival[i]` describe the exact same arrival moment!
            if reached[i] {
                continue;
            }
            let cur = [fx_f64(m.pos[0]), fx_f64(m.pos[2])];
            let disp = ((cur[0] - prev[i][0]).powi(2) + (cur[1] - prev[i][1]).powi(2)).sqrt();
            prev[i] = cur;
            rejections += m.last_window_rejections;
            if m.blocked {
                contacts += 1;
            }
            tilt_sum += fx_f64(m.hull.up.y).clamp(-1.0, 1.0).acos().to_degrees();
            tilt_n += 1;
            if verdict.arrived() {
                reached[i] = true;
                arrival[i] = t + 1;
            } else {
                all_done = false;
                if t >= 12 {
                    let cruise = m.speed.max(1) as f64;
                    let cruise_step = cruise / (sim_core::TICKS_PER_SECOND as f64);
                    let vel = fx_f64(m.drive.vel.abs());
                    if vel < cruise * 0.15 || disp < cruise_step * 0.10 {
                        stalls += 1;
                    }
                }
            }
        }
        if all_done {
            break;
        }
    }

    let mut progress_sum = 0.0f64;
    let mut reached_cnt = 0u32;
    let mut arr_sum = 0.0f64;
    for i in 0..n {
        let d0 = ((start[i][0] - arena.goals[i][0] as f64).powi(2)
            + (start[i][1] - arena.goals[i][1] as f64).powi(2))
        .sqrt();
        let d1 = ((prev[i][0] - arena.goals[i][0] as f64).powi(2)
            + (prev[i][1] - arena.goals[i][1] as f64).powi(2))
        .sqrt();
        progress_sum += (d0 - d1).max(0.0);
        if reached[i] {
            reached_cnt += 1;
        }
        arr_sum += arrival[i] as f64;
    }

    let mean_arr = arr_sum / (n as f64);
    let mean_tilt = tilt_sum / (tilt_n.max(1) as f64);
    let nf = n as f64;
    let score = (progress_sum / nf) * 0.65
        + (reached_cnt as f64 / nf) * 90.0
        + ((arena.ticks as f64 - mean_arr).max(0.0)) * 0.45
        - (stalls as f64 / nf) * 0.85
        - (rejections as f64 / nf) * 0.12
        - (contacts as f64 / nf) * 0.70
        - (mean_tilt - 3.0).max(0.0) * 6.0;

    let group_completed = reached_cnt == n as u32;
    ArenaMetrics {
        score,
        reached: reached_cnt,
        total_units: n as u32,
        unit_reached: reached,
        radius_entry_ticks,
        order_completed_ticks,
        group_completed,
        mean_arrival: mean_arr,
        stalls,
        rejections,
        contacts,
        mean_tilt_deg: mean_tilt,
    }
}

/// Hard per-participant & group-completion promotion gate (`Review #19`).
/// Scalar score gains on other arenas NEVER excuse losing an arrived participant
/// or breaking a completed group order relative to the baseline pack.
fn check_promotion_gate(pairs: &[(&str, &ArenaMetrics, &ArenaMetrics)]) -> Result<(), String> {
    let mut losses: Vec<String> = Vec::new();
    for &(name, base, cand) in pairs {
        let len = base.unit_reached.len().max(cand.unit_reached.len());
        for u in 0..len {
            let b_ok = base.unit_reached.get(u).copied().unwrap_or(false);
            let c_ok = cand.unit_reached.get(u).copied().unwrap_or(false);
            if b_ok && !c_ok {
                let b_rad = base.radius_entry_ticks.get(u).copied().flatten();
                let b_ord = base.order_completed_ticks.get(u).copied().flatten();
                losses.push(format!(
                    "{name}#{u} (base=arrived[rad={b_rad:?},ord={b_ord:?}] -> cand=lost, group {}/{} -> {}/{})",
                    base.reached, base.total_units, cand.reached, cand.total_units
                ));
            }
        }
        if base.group_completed && !cand.group_completed && losses.iter().all(|s| !s.starts_with(name)) {
            losses.push(format!(
                "{name} group_incomplete ({}/{} -> {}/{})",
                base.reached, base.total_units, cand.reached, cand.total_units
            ));
        }
    }
    if losses.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "participant arrival regression ({} lost): {}",
            losses.len(),
            losses.join("; ")
        ))
    }
}

/// Apply parameter vector `[nav_w1, nav_b1, nav_w2, nav_b2, nav_weight, quad_motor_w, octo_motor_w, motor_w2_delta]`
/// onto a base `v4` `Tuning`.
fn apply_v5_params(base: &Tuning, vals: &[i32]) -> Result<Tuning, String> {
    const N_NAV_W1: usize = NAV_HID * NAV_IN;
    const N_NAV_B1: usize = NAV_HID;
    const N_NAV_W2: usize = NAV_OUT * NAV_HID;
    const N_NAV_B2: usize = NAV_OUT;
    const N_MOT_W2: usize = MOTOR_OUT * MOTOR_HID;
    const N_MOT_B2: usize = MOTOR_OUT;
    const TOTAL: usize = N_NAV_W1 + N_NAV_B1 + N_NAV_W2 + N_NAV_B2 + 3 + N_MOT_W2 + N_MOT_B2;
    if vals.len() != TOTAL {
        return Err(format!("expected {TOTAL} v5 ints, got {}", vals.len()));
    }
    let mut t = base.clone();
    t.enabled = true;
    t.mode = LocomotionMode::Hybrid;
    t.nav_steer_max_deg = 28;
    t.nav_speed_min_pct = 45;
    let mut p = 0usize;
    for slot in &mut t.nav_w1 {
        *slot = vals[p].clamp(-127, 127) as i8;
        p += 1;
    }
    for slot in &mut t.nav_b1 {
        *slot = vals[p].clamp(-i32::from(MAX_BIAS), i32::from(MAX_BIAS)) as i16;
        p += 1;
    }
    for slot in &mut t.nav_w2 {
        *slot = vals[p].clamp(-127, 127) as i8;
        p += 1;
    }
    for slot in &mut t.nav_b2 {
        *slot = vals[p].clamp(-i32::from(MAX_BIAS), i32::from(MAX_BIAS)) as i16;
        p += 1;
    }
    t.nav_weight_milli = vals[p].clamp(0, 600);
    p += 1;
    t.quad_motor_weight_milli = vals[p].clamp(0, 180);
    p += 1;
    t.octo_motor_weight_milli = vals[p].clamp(0, 180);
    p += 1;
    for slot in &mut t.motor_w2 {
        *slot = vals[p].clamp(-127, 127) as i8;
        p += 1;
    }
    for slot in &mut t.motor_b2 {
        *slot = vals[p].clamp(-i32::from(MAX_BIAS), i32::from(MAX_BIAS)) as i16;
        p += 1;
    }
    // Keep unused MOTOR_IN reference clean
    let _ = MOTOR_IN;
    t.validate()?;
    Ok(t)
}

fn run_benchmark(v4_path: &str, v5_path: &str, report_csv: &str) {
    let arenas = build_arenas(None);
    let plain = Arc::new(Tuning::disabled_zero());
    let v4 = Arc::new(Tuning::from_ron(&fs::read_to_string(v4_path).expect("read v4")).expect("parse v4"));
    let v5 = Arc::new(Tuning::from_ron(&fs::read_to_string(v5_path).expect("read v5")).expect("parse v5"));

    let mut csv = String::from(
        "arena,split,plain_score,v4_score,v5_score,plain_reach,v4_reach,v5_reach,plain_stalls,v4_stalls,v5_stalls,plain_rej,v4_rej,v5_rej,plain_contacts,v4_contacts,v5_contacts,plain_tilt,v4_tilt,v5_tilt,v5_group_completed,v5_last_radius_tick,v5_last_order_tick\n",
    );
    println!(
        "{:<30} | {:<7} | {:>7} -> {:>7} -> {:>7} | stalls {:>3}->{:>3}->{:>3} | rej {:>4}->{:>4}->{:>4} | reach",
        "arena", "split", "plain", "v4", "v5", "pl", "v4", "v5", "pl", "v4", "v5"
    );

    let mut sum_p = 0.0;
    let mut sum_4 = 0.0;
    let mut sum_5 = 0.0;
    let mut st_p = 0u32;
    let mut st_4 = 0u32;
    let mut st_5 = 0u32;
    let mut rj_p = 0u32;
    let mut rj_4 = 0u32;
    let mut rj_5 = 0u32;
    let mut gate_rows: Vec<(&'static str, ArenaMetrics, ArenaMetrics)> = Vec::with_capacity(arenas.len());

    for a in &arenas {
        let mp = eval_arena(a, plain.clone());
        let m4 = eval_arena(a, v4.clone());
        let m5 = eval_arena(a, v5.clone());
        let sp = match a.split {
            Split::TrainTraffic => "TRAFFIC",
            Split::TrainEyes => "EYES",
            Split::Holdout => "HOLDOUT",
        };
        println!(
            "{:<30} | {:<7} | {:>7.2} -> {:>7.2} -> {:>7.2} | stalls {:>3}->{:>3}->{:>3} | rej {:>4}->{:>4}->{:>4} | arr {:>5.1}->{:>5.1}->{:>5.1} | {}/{}/{}/{}",
            a.name,
            sp,
            mp.score,
            m4.score,
            m5.score,
            mp.stalls,
            m4.stalls,
            m5.stalls,
            mp.rejections,
            m4.rejections,
            m5.rejections,
            mp.mean_arrival,
            m4.mean_arrival,
            m5.mean_arrival,
            mp.reached,
            m4.reached,
            m5.reached,
            m5.total_units,
        );
        let last_rad = m5
            .radius_entry_ticks
            .iter()
            .filter_map(|t| *t)
            .max()
            .unwrap_or(0);
        let last_ord = m5
            .order_completed_ticks
            .iter()
            .filter_map(|t| *t)
            .max()
            .unwrap_or(0);
        csv.push_str(&format!(
            "{},{},{:.3},{:.3},{:.3},{},{},{},{},{},{},{},{},{},{},{},{},{:.2},{:.2},{:.2},{},{},{}\n",
            a.name,
            sp,
            mp.score,
            m4.score,
            m5.score,
            mp.reached,
            m4.reached,
            m5.reached,
            mp.stalls,
            m4.stalls,
            m5.stalls,
            mp.rejections,
            m4.rejections,
            m5.rejections,
            mp.contacts,
            m4.contacts,
            m5.contacts,
            mp.mean_tilt_deg,
            m4.mean_tilt_deg,
            m5.mean_tilt_deg,
            m5.group_completed,
            last_rad,
            last_ord,
        ));
        sum_p += mp.score;
        sum_4 += m4.score;
        sum_5 += m5.score;
        st_p += mp.stalls;
        st_4 += m4.stalls;
        st_5 += m5.stalls;
        rj_p += mp.rejections;
        rj_4 += m4.rejections;
        rj_5 += m5.rejections;
        gate_rows.push((a.name, m4, m5));
    }
    let nf = arenas.len() as f64;
    println!(
        "\nMEAN SCORE: plain={:.2} -> v4={:.2} -> v5={:.2} (delta vs v4: {:+.2}) | total stalls: {} -> {} -> {} | total rej: {} -> {} -> {}",
        sum_p / nf,
        sum_4 / nf,
        sum_5 / nf,
        (sum_5 - sum_4) / nf,
        st_p,
        st_4,
        st_5,
        rj_p,
        rj_4,
        rj_5
    );
    let gate_refs: Vec<(&str, &ArenaMetrics, &ArenaMetrics)> =
        gate_rows.iter().map(|(n, b, c)| (*n, b, c)).collect();
    match check_promotion_gate(&gate_refs) {
        Ok(()) => println!("PROMOTION_GATE: PASS (0 participant arrival regressions)"),
        Err(report) => println!("PROMOTION_GATE: FAIL ({report})"),
    }
    if let Some(parent) = std::path::Path::new(report_csv).parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(report_csv, csv).expect("write v5 report csv");
}

fn serve_loop(base_ron_path: &str, watch_every: Option<&str>) {
    let base = Tuning::from_ron(&fs::read_to_string(base_ron_path).expect("read base v4"))
        .expect("parse base v4");
    let mut attempts = Attempts::open(watch_every).unwrap_or_else(|e| {
        eprintln!("navigation attempt setup: {e}");
        None
    });
    let mut watch_start = Vec::new();
    let arenas = build_arenas(attempts.as_ref().map(|_| &mut watch_start));
    let train_arenas: Vec<&Arena> = arenas
        .iter()
        .filter(|a| a.split != Split::Holdout)
        .collect();
    let holdout_arenas: Vec<&Arena> = arenas
        .iter()
        .filter(|a| a.split == Split::Holdout)
        .collect();

    // Precompute v4 reference across all arenas (`train + holdout`) for hinge penalty & promotion gate!
    let base_arc = Arc::new(base.clone());
    let base_all_metrics: Vec<ArenaMetrics> = arenas
        .par_iter()
        .map(|a| eval_arena(a, base_arc.clone()))
        .collect();
    let base_scores: Vec<f64> = arenas
        .iter()
        .zip(&base_all_metrics)
        .filter(|(a, _)| a.split != Split::Holdout)
        .map(|(_, m)| m.score)
        .collect();
    let base_mean = base_scores.iter().sum::<f64>() / (base_scores.len() as f64);

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    writeln!(
        out,
        "READY train={} holdout={} base_mean={:.4}",
        train_arenas.len(),
        holdout_arenas.len(),
        base_mean
    )
    .unwrap();
    out.flush().unwrap();

    for line in stdin.lock().lines() {
        let line = line.expect("read line");
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == "QUIT" {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("GATE ") {
            let vals: Vec<i32> = rest
                .split(',')
                .filter(|s| !s.is_empty())
                .map(|s| s.parse::<i32>().expect("int"))
                .collect();
            match apply_v5_params(&base, &vals) {
                Ok(t) => {
                    let cand_arc = Arc::new(t);
                    let cand_metrics: Vec<ArenaMetrics> = arenas
                        .par_iter()
                        .map(|a| eval_arena(a, cand_arc.clone()))
                        .collect();
                    let pairs: Vec<(&str, &ArenaMetrics, &ArenaMetrics)> = arenas
                        .iter()
                        .zip(&base_all_metrics)
                        .zip(&cand_metrics)
                        .map(|((a, b), c)| (a.name, b, c))
                        .collect();
                    match check_promotion_gate(&pairs) {
                        Ok(()) => writeln!(out, "GATE_PASS").unwrap(),
                        Err(report) => writeln!(out, "GATE_FAIL {report}").unwrap(),
                    }
                }
                Err(e) => writeln!(out, "GATE_FAIL invalid_params: {e}").unwrap(),
            }
            out.flush().unwrap();
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("SAVE ") {
            let (path, raw_nums) = rest.rsplit_once(' ').expect("save path and vector");
            let vals: Vec<i32> = raw_nums
                .split(',')
                .filter(|s| !s.is_empty())
                .map(|s| s.parse::<i32>().expect("int"))
                .collect();
            let t = apply_v5_params(&base, &vals).expect("valid v5 params");
            write_atomic_ron(Path::new(path), &t.to_ron_string()).expect("write RON");
            writeln!(out, "SAVED {path}").unwrap();
            out.flush().unwrap();
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("EVAL_BATCH ") {
            let candidates: Vec<Vec<i32>> = rest
                .split(';')
                .filter(|s| !s.is_empty())
                .map(|c| {
                    c.split(',')
                        .filter(|s| !s.is_empty())
                        .map(|s| s.parse::<i32>().expect("int"))
                        .collect()
                })
                .collect();
            let evaluate = || {
                candidates
                    .par_iter()
                    .map(|vals| {
                        let t = match apply_v5_params(&base, vals) {
                            Ok(t) => Arc::new(t),
                            Err(_) => return (-1e6, -1e6),
                        };
                        let mut sum = 0.0f64;
                        let mut reg_pen = 0.0f64;
                        for (idx, a) in train_arenas.iter().enumerate() {
                            let res =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    eval_arena(a, t.clone())
                                }));
                            let m = match res {
                                Ok(m) => m,
                                Err(_) => return (-1e5, -1e5),
                            };
                            sum += m.score;
                            let drop = (base_scores[idx] - m.score).max(0.0);
                            reg_pen += drop * 1.5;
                        }
                        let mean = sum / (train_arenas.len() as f64);
                        let fitness = mean - reg_pen / (train_arenas.len() as f64);
                        (fitness, mean)
                    })
                    .collect::<Vec<_>>()
            };
            let scores = if let Some(attempts) = &mut attempts {
                let samples: Vec<_> = attempts.batch(candidates.len()).collect();
                let arena = &arenas[0];
                let (scores, recordings) = rayon::join(evaluate, || {
                    samples
                        .into_par_iter()
                        .map(|(c, ordinal)| {
                            let recorded = apply_v5_params(&base, &candidates[c])
                                .map_err(io::Error::other)
                                .and_then(|tuning| {
                                    let (tape, metrics) =
                                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                            || record_arena(arena, &watch_start, Arc::new(tuning)),
                                        ))
                                        .map_err(
                                            |_| io::Error::other("navigation recording panicked"),
                                        )?;
                                    Ok((metrics.score, verify_tape(&tape)?))
                                });
                            (c, ordinal, recorded)
                        })
                        .collect::<Vec<_>>()
                });
                for (candidate, ordinal, recorded) in recordings {
                    match recorded.and_then(|(score, bytes)| {
                        attempts.publish(ordinal, &bytes)?;
                        Ok(score)
                    }) {
                        Ok(score) => {
                            writeln!(
                                out,
                                "WATCH_SAMPLE\t{ordinal}\t{candidate}\t{}\t{score:.3}",
                                arena.name
                            )
                            .unwrap();
                            out.flush().unwrap();
                        }
                        Err(e) => eprintln!("navigation attempt {ordinal}: {e}"),
                    }
                }
                scores
            } else {
                evaluate()
            };
            let line_out: Vec<String> = scores
                .iter()
                .map(|(f, m)| format!("{f:.4}:{m:.4}"))
                .collect();
            writeln!(out, "SCORES {}", line_out.join(";")).unwrap();
            out.flush().unwrap();
        }
    }
}

fn main() {
    rayon::ThreadPoolBuilder::new()
        .num_threads(
            std::env::var("RTS_ML_THREADS")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(4)
                .clamp(1, 64),
        )
        .build_global()
        .ok();
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("--serve") {
        let watch_every = args
            .windows(2)
            .find(|w| w[0] == "--watch-every")
            .map(|w| w[1].as_str());
        let base_ron = args
            .get(2)
            .filter(|s| s.as_str() != "--watch-every")
            .map(|s| s.as_str())
            .unwrap_or("data/walking-ml.ron");
        serve_loop(base_ron, watch_every);
    } else if args.get(1).map(|s| s.as_str()) == Some("--benchmark") {
        let v4 = args
            .get(2)
            .map(|s| s.as_str())
            .unwrap_or("data/walking-ml.ron");
        let v5 = args.get(3).map(|s| s.as_str()).unwrap_or("data/walking-ml.ron");
        let csv = args
            .get(4)
            .map(|s| s.as_str())
            .unwrap_or("out/walking-ml-v5/benchmark-v5.csv");
        run_benchmark(v4, v5, csv);
    } else {
        eprintln!("Usage:\n  train_walking_v5 --serve <base_v4.ron> [--watch-every N]\n  train_walking_v5 --benchmark <v4.ron> <v5.ron> <out.csv>");
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intact_navigation_attempt_matches_scored_arena_and_replays() {
        let mut before_orders = Vec::new();
        let arena = strider_bridge(Some(&mut before_orders));
        let mut tuning = Tuning::from_ron(include_str!("../../../../data/walking-ml.ron")).unwrap();
        tuning.nav_weight_milli = 300;
        tuning.nav_b2[0] = 50;
        let tuning = Arc::new(tuning);
        let mut scored = restore_arena(&arena, tuning.clone());
        let expected = evaluate_arena(&arena, &mut scored);
        let (tape, recorded) = record_arena(&arena, &before_orders, tuning.clone());
        // Both worlds need the same serialized pack for the whole-state comparison.
        // Normal scoring applies the override per actor, so set the range-level metadata here.
        scored.set_walking_ml_override(Some(tuning));
        assert_eq!(tape.records.len(), arena.goals.len());
        assert_eq!(tape.end_hash, scored.state_hash());
        assert_eq!(recorded.score.to_bits(), expected.score.to_bits());
        verify_tape(&tape).expect("navigation attempt replays to the recorded hash");
    }

    #[test]
    fn promotion_gate_rejects_single_lost_participant_despite_higher_mean_score() {
        let base_bridge = ArenaMetrics {
            score: 80.0,
            reached: 2,
            total_units: 4,
            unit_reached: vec![true, true, false, false],
            group_completed: false,
            ..ArenaMetrics::default()
        };
        let cand_bridge = ArenaMetrics {
            score: 72.0,
            reached: 1,
            total_units: 4,
            unit_reached: vec![true, false, false, false],
            group_completed: false,
            ..ArenaMetrics::default()
        };
        let base_holdout = ArenaMetrics {
            score: 40.0,
            reached: 0,
            total_units: 4,
            unit_reached: vec![false, false, false, false],
            group_completed: false,
            ..ArenaMetrics::default()
        };
        let cand_holdout = ArenaMetrics {
            score: 145.0,
            reached: 3,
            total_units: 4,
            unit_reached: vec![true, true, true, false],
            group_completed: false,
            ..ArenaMetrics::default()
        };

        let pairs = [
            ("traffic_bridge_2v2_striders", &base_bridge, &cand_bridge),
            ("holdout_bridge_mixed_2v2", &base_holdout, &cand_holdout),
        ];
        let err = check_promotion_gate(&pairs)
            .expect_err("losing participant #1 must reject promotion even when holdout improves");
        assert!(
            err.contains("traffic_bridge_2v2_striders#1"),
            "report must name exact lost participant, got: {err}"
        );
        assert!(
            err.contains("group 2/4 -> 1/4"),
            "report must include group arrival delta, got: {err}"
        );

        let clean_pairs = [
            ("traffic_bridge_2v2_striders", &base_bridge, &base_bridge),
            ("holdout_bridge_mixed_2v2", &base_holdout, &cand_holdout),
        ];
        assert!(check_promotion_gate(&clean_pairs).is_ok());
    }
}
