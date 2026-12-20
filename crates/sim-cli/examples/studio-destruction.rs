//! Exercise an imported unit through normal game ticks, including save/restore.
//! Supply an image-unit scene and an empty directory for native viewer snapshots.
use modding::{
    explosion::ExplosionConfig,
    range::{RangeLayout, RangeUnitKind, StudioDrive},
};
use sim_core::blast::{battle::Order, BlastRange, SnapshotLimits};
use std::{collections::BTreeMap, fs, path::Path};

// Source coordinates -> (cut, finish, surface). Compare the actual handoff,
// independently of both snapshot serialization and state_hash.
type Remains = BTreeMap<[u8; 3], (u8, u8, u8)>;

fn save(r: &BlastRange, config: &ExplosionConfig, dir: &Path, name: &str) -> Remains {
    let bytes = r.snapshot();
    let hash = r.state_hash();
    let restored =
        BlastRange::restore_with_limits(config.clone(), &bytes, SnapshotLimits::DEFAULT).unwrap();
    assert_eq!(hash, restored.state_hash());
    let u = &r.units[0];
    let original = u.authored_template().expect("expected imported unit");
    // Range fragments refer to the template by unit index, not team.
    // Once the hull is empty the sparse chunk coordinates ARE the wreck.
    let copy_template = restored.units[0].authored_template().unwrap();
    let b = &u.body;
    let copy = &restored.units[0].body;
    let pieces = &r.matter.debris.fragments;
    let copies = &restored.matter.debris.fragments;
    assert_eq!(pieces.len(), copies.len());
    let mut remains = Remains::new();
    let mut detached_shapes = 0;
    let mut limb_cells = std::collections::BTreeSet::new();
    let mut active = 0;
    assert_eq!(u.seg_frames, restored.units[0].seg_frames);
    assert_eq!(u.seg_gone, restored.units[0].seg_gone);
    for (i, seg) in b.segments.iter().enumerate() {
        let live = &seg.body;
        let saved = &copy.segments[i].body;
        let src = &original.segments[i].body;
        for z in 0..usize::from(src.vol.nz) {
            for y in 0..usize::from(src.vol.ny) {
                for x in 0..usize::from(src.vol.nx) {
                    assert_eq!(live.vol.get(x, y, z), saved.vol.get(x, y, z));
                    if !live.vol.get(x, y, z) {
                        continue;
                    }
                    assert!(src.vol.get(x, y, z));
                    assert_eq!(src.cut_at(x, y, z), live.cut_at(x, y, z));
                    assert_eq!(src.cut_at(x, y, z), saved.cut_at(x, y, z));
                    assert_eq!(src.finish_at(x, y, z), live.finish_at(x, y, z));
                    assert_eq!(live.finish_at(x, y, z), saved.finish_at(x, y, z));
                    assert_eq!(live.part_at(x, y, z), saved.part_at(x, y, z));
                    assert_eq!(live.surface_at(x, y, z), saved.surface_at(x, y, z));
                    active += 1;
                }
            }
        }
    }
    for (piece, saved) in pieces.iter().zip(copies) {
        let Some(chunk) = piece.chunk.as_deref() else {
            continue;
        };
        if chunk.template != 0 {
            continue;
        }
        assert_eq!(chunk.owner, 1);
        let other = saved.chunk.as_deref().expect("lost chunk");
        assert_eq!(
            (chunk.owner, chunk.template, chunk.segment),
            (other.owner, other.template, other.segment)
        );
        assert_eq!(chunk.cells, other.cells);
        assert_eq!(chunk.dents, other.dents);
        for &cell in &chunk.cells {
            let [x, y, z] = cell.map(usize::from);
            if let Some(i) = chunk.segment {
                let src = &original.segments[usize::from(i)].body;
                let dst = &copy_template.segments[usize::from(i)].body;
                assert!(limb_cells.insert((i, cell)));
                assert!(src.vol.get(x, y, z) && dst.vol.get(x, y, z));
                assert_eq!(src.cut_at(x, y, z), dst.cut_at(x, y, z));
                assert_eq!(src.finish_at(x, y, z), dst.finish_at(x, y, z));
                continue;
            }
            let record = (
                original.cut_at(x, y, z),
                original.finish_at(x, y, z),
                original.surface_at(x, y, z),
            );
            assert!(
                remains.insert(cell, record).is_none(),
                "duplicate cell {cell:?}"
            );
            assert!(!b.vol.get(x, y, z));
            assert!(original.vol.get(x, y, z) && copy_template.vol.get(x, y, z));
            assert_eq!(original.cut_at(x, y, z), copy_template.cut_at(x, y, z));
            assert_eq!(
                original.finish_at(x, y, z),
                copy_template.finish_at(x, y, z)
            );
            assert_eq!(
                original.surface_at(x, y, z),
                copy_template.surface_at(x, y, z)
            );
            assert_eq!(original.part_at(x, y, z), copy_template.part_at(x, y, z));
            detached_shapes += usize::from(original.cut_at(x, y, z) != 0);
        }
    }
    assert_eq!(limb_cells.len(), u.seg_detached);
    print!(
        "limbs={active}/{} debris={}/{} ",
        limb_cells.len(),
        remains.len(),
        detached_shapes
    );
    assert_eq!(remains.len(), u.detached);
    assert_eq!(
        (b.vol.nx, b.vol.ny, b.vol.nz),
        (copy.vol.nx, copy.vol.ny, copy.vol.nz)
    );
    assert_eq!(b.solid_count(), copy.solid_count());
    let mut shapes = 0;
    for z in 0..b.vol.nz as usize {
        for y in 0..b.vol.ny as usize {
            for x in 0..b.vol.nx as usize {
                let present = b.vol.get(x, y, z);
                assert_eq!(present, copy.vol.get(x, y, z));
                if !present {
                    continue;
                }
                assert!(original.vol.get(x, y, z));
                assert_eq!(b.cut_at(x, y, z), copy.cut_at(x, y, z));
                assert_eq!(b.cut_at(x, y, z), original.cut_at(x, y, z));
                assert_eq!(b.finish_at(x, y, z), copy.finish_at(x, y, z));
                assert_eq!(b.part_at(x, y, z), copy.part_at(x, y, z));
                assert_eq!(b.surface_at(x, y, z), copy.surface_at(x, y, z));
                assert_eq!(b.finish_at(x, y, z), original.finish_at(x, y, z));
                let record = (
                    b.cut_at(x, y, z),
                    b.finish_at(x, y, z),
                    b.surface_at(x, y, z),
                );
                assert!(remains
                    .insert([x as u8, y as u8, z as u8], record)
                    .is_none());
                shapes += usize::from(record.0 != 0);
            }
        }
    }
    print!("shaped={shapes} ");
    println!(
        "{name} tick={} alive={} cells={} detached={} revision={} hash={hash:016x}",
        r.tick,
        u.status.alive,
        u.body.solid_count(),
        u.detached,
        u.revision
    );
    fs::write(dir.join(format!("{name}.bin")), bytes).unwrap();
    remains
}

// Play a packaged scene with no CLI-injected orders after loading.
fn check_replay(dir: &Path, config: &ExplosionConfig, from: &str, end: &BlastRange) {
    let bytes = fs::read(dir.join(format!("{from}.bin"))).unwrap();
    let mut replay =
        BlastRange::restore_with_limits(config.clone(), &bytes, SnapshotLimits::DEFAULT).unwrap();
    assert!(replay.tick < end.tick);
    while replay.tick < end.tick {
        replay.step();
    }
    assert_eq!(replay.state_hash(), end.state_hash(), "replay of {from}");
}

fn count_lost(r: &BlastRange, start: u32) -> bool {
    r.units[0].body.solid_count() * 100 < start * 85
}
// Reconstruct the packed source from physical cells. Counts alone miss a wrong
// pivot, a duplicated cell replacing a hole, and finishes lost in a moving part.
fn verify_import(def: &modding::range::RangeBody, r: &BlastRange) {
    if def.voxels.is_none() {
        return;
    }
    let body = &r.units[0].body;
    let size = def.size.map(usize::from);
    let mut codes = vec![0u8; size.iter().product()];
    let mut shapes = vec![0u8; codes.len()];
    let mut offsets = vec![[0i32; 3]];
    for seg in &body.segments {
        let a = &seg.attach;
        let parent = offsets[usize::from(a.parent)];
        offsets.push([
            parent[0] + i32::from(a.at.0) - i32::from(a.pivot.0),
            parent[1] + i32::from(a.at.1) - i32::from(a.pivot.1),
            parent[2] + i32::from(a.at.2) - i32::from(a.pivot.2),
        ]);
    }
    let parts = std::iter::once(body).chain(body.segments.iter().map(|s| &s.body));
    for (part, off) in parts.zip(offsets) {
        assert_eq!(part.mm, body.mm);
        for z in 0..usize::from(part.vol.nz) {
            for y in 0..usize::from(part.vol.ny) {
                for x in 0..usize::from(part.vol.nx) {
                    if !part.vol.get(x, y, z) {
                        continue;
                    }
                    let mut p = [x, y, z];
                    for i in 0..3 {
                        p[i] = p[i].checked_add_signed(off[i] as isize).unwrap();
                        assert!(p[i] < size[i], "outside grid {p:?}");
                    }
                    let index = p[0] + size[0] * (p[1] + size[1] * p[2]);
                    assert_eq!(codes[index], 0, "overlap at {p:?}");
                    codes[index] = (part.finish_at(x, y, z) << 4) | (part.part_at(x, y, z) as u8 + 1);
                    shapes[index] = part.cut_at(x, y, z);
                }
            }
        }
    }
    let mut cuts = vec![0; codes.len()];
    for (i, code) in def.cut_cells().map(Option::unwrap) {
        cuts[i] = code;
    }
    for (i, src) in def.voxel_codes().map(Option::unwrap).enumerate() {
        assert_eq!(codes[i], src, "cell {i}: occupancy, role or finish");
        assert_eq!(shapes[i], cuts[i], "cell {i}: slope or slab");
    }
    println!("physical grid checked: {} cells, {} parts", codes.len(), body.segments.len() + 1);
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let expect_transfer = args.len() == 4 && args[3] == "--expect-transfer";
    let expect_survival = args.len() == 4 && args[3] == "--expect-survival";
    let course = args.len() == 4 && args[3] == "--course";
    let mirrored = args.len() == 4 && args[3] == "--drive-mirrored";
    let drive = mirrored || course || (args.len() == 4 && args[3] == "--drive");
    assert!(
        args.len() == 3 || expect_transfer || expect_survival || drive,
        "expected scene.ron and a new snapshot directory [--expect-transfer | --expect-survival | --drive | --drive-mirrored | --course]"
    );
    let dir = Path::new(&args[2]);
    fs::create_dir(dir).unwrap();
    let config = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut scene = RangeLayout::from_ron(&fs::read_to_string(&args[1]).unwrap()).unwrap();
    assert_eq!(scene.units.len(), 1);
    let source = scene.unit_bodies[&0].clone();
    if drive {
        let def = &source;
        let drive = def.mobility.expect("expected a mobile raster");
        if course {
            assert_eq!(drive, StudioDrive::Hybrid);
            let terrain = scene.heightfield.as_mut().unwrap();
            assert_eq!((terrain.cell, terrain.size), (32, [16, 16]));
            for row in terrain.heights.chunks_exact_mut(16) {
                row[10..].fill(82);
            }
            scene.units[0].at[0] = 192;
        }
        let count = def.voxel_codes().flatten().filter(|v| *v != 0).count();
        let mut r = BlastRange::with_layout(config.clone(), scene).unwrap();
        verify_import(&source, &r);
        let u = &r.units[0];
        let total = u
            .body
            .segments
            .iter()
            .map(|s| s.body.solid_count() as usize)
            .sum::<usize>()
            + u.body.solid_count() as usize;
        assert_eq!(total, count);
        let start = u.at;
        let initial = u.seg_frames.clone();
        let mut phases = std::collections::BTreeSet::new();
        let mut previous = initial.clone();
        let mut max_ankle_step = fx::Fx::ZERO;
        let mut turns = vec![false; initial.len()];
        let joint = drive == StudioDrive::Joint;
        assert!(!mirrored || joint, "mirrored course requires a hinged body");
        let sign = if mirrored { -1 } else { 1 };
        let mut bent = false;
        assert_eq!(turns.len(), if joint { 1 } else if drive == StudioDrive::Wheels { 4 } else { 12 });
        let distance = if course { 232 } else { 120 };
        let mut last = (u.motion.phase, u.motion.wheel_phase());
        let mut runs: Vec<(&str, usize)> = Vec::new();
        assert!(r.battle_order(0, Order::Move, Some([start[0] + distance, start[2] + if joint { sign * 108 } else { 0 }])));
        save(&r, &config, dir, "start");
        let duration = if course { 300 } else { 180 };
        for i in 1..=duration {
            r.step();
            let u = &r.units[0];
            let now = (u.motion.phase, u.motion.wheel_phase());
            phases.insert(now);
            if drive == StudioDrive::Hybrid && now != last {
                assert!(last.0 == now.0 || last.1 == now.1);
                let mode = if now.1 != last.1 { "roll" } else { "walk" };
                if mode == "roll" {
                    assert!(u.motion.feet.iter().all(|f| f.ready()));
                }
                if runs.last().is_none_or(|r| r.0 != mode) {
                    println!("tick {i} x={} {mode} floors={:?}", u.at[0], u.motion.floors);
                    runs.push((mode, 0));
                }
                runs.last_mut().unwrap().1 += 1;
            }
            last = now;
            if course {
                for foot in u.body.legs.iter().filter_map(|leg| leg.foot) {
                    let j = usize::from(foot);
                    let d = u.seg_frames[j].base.sub(previous[j].base);
                    max_ankle_step = max_ankle_step.max(d.len_sq());
                }
                previous.clone_from(&u.seg_frames);
            }
            for (j, f) in u.seg_frames.iter().enumerate() {
                turns[j] |= f.x != initial[j].x || f.y != initial[j].y;
            }
            if joint {
                let axis = u.seg_frames[0].x;
                assert!(axis.dot(u.pose.x) >= fx::Fx::from_ratio(93, 100), "hinge beyond stop");
                if u.motion.drive.yaw_rate == 0 {
                    assert_eq!(axis, u.pose.x, "trailer failed to straighten");
                }
            }
            if joint && !bent && u.seg_frames[0].x.dot(u.pose.x) < fx::Fx::from_ratio(98,100) {
                let side = u.seg_frames[0].x.dot(u.pose.z);
                assert!(if mirrored { side > fx::Fx::ZERO } else { side < fx::Fx::ZERO });
                bent = true;
                save(&r, &config, dir, "bend");
            }
            if matches!(i, 12 | 25 | 50 | 90 | 180) {
                save(&r, &config, dir, &format!("move-{i}"));
            }
        }
        let u = &r.units[0];
        println!(
            "from {start:?} to {:?} phases={} joints={turns:?} gone={:?}",
            u.at,
            phases.len(),
            u.seg_gone
        );
        assert!(u.at[0] - start[0] > 50 && (joint || phases.len() > 5));
        if joint {
            assert!(bent && sign * (u.at[2] - start[2]) > 45);
            check_replay(dir, &config, "bend", &r);
        }
        for (i, &turned) in turns.iter().enumerate() {
            // Walking soles follow the ankle but stay level on this flat course.
            let sole = u.body.legs.iter().any(|leg| leg.foot == Some(i as u8));
            if (drive == StudioDrive::Hybrid && !course && !sole)
                || (drive == StudioDrive::Walk && sole)
            {
                continue;
            }
            assert!(turned, "segment {i} stayed rigid");
        }
        assert!(u.seg_gone.iter().all(|v| !*v));
        if drive == StudioDrive::Hybrid {
            println!("modes={runs:?}");
            let modes: Vec<_> = runs.iter().map(|r| r.0).collect();
            assert!(runs.iter().all(|&(_, n)| n >= 10), "unstable mode change");
            assert!(u.at[0] >= start[0] + distance - 4);
            if course {
                assert_eq!(modes, ["roll", "walk", "roll"]);
                println!("largest axle displacement per tick {:?}", max_ankle_step.sqrt());
                // On this fixture a wheel must never jump an entire metre in a tick.
                assert!(max_ankle_step < fx::Fx::from_int(100));
                check_replay(dir, &config, "move-90", &r);
            } else {
                assert_eq!(modes, ["roll"]);
            }
        }
        check_replay(dir, &config, "move-25", &r);
        check_replay(dir, &config, "start", &r);
        return;
    }
    let mut other = scene.units[0].clone();
    other.kind = RangeUnitKind::Tank;
    scene.units[0].allied = false;
    other.allied = true;
    // Rigid Studio hulls have no limbs. Stop conventional fire at the first
    // qualifying breach, preserving the original segmented survival fixture.
    let rigid_hit = expect_survival && source.mobility.is_none();
    other.weapon = Some(if rigid_hit {
        modding::range::RangeLoadout::Blast
    } else {
        modding::range::RangeLoadout::Annihilation
    });
    other.at = [400, 80, 360];
    scene.units.push(other);
    scene.unit_yaws.push(2);
    let mut r = BlastRange::with_layout(config.clone(), scene).unwrap();
    verify_import(&source, &r);
    r.start_battle().unwrap();
    let at = r.units[0].at;
    let target = if rigid_hit {
        [at[0], at[1] + 10, at[2] + 12]
    } else {
        [at[0], at[1] + 35, at[2] + 3]
    };
    assert!(r.battle_order(1, Order::Ground(target), None));

    save(&r, &config, dir, "before");
    let start = r.units[0].body.solid_count();
    let limb_cells = |r: &BlastRange| r.units[0].body.segments.iter()
        .map(|s| s.body.solid_count()).sum::<u32>();
    let original_limbs = limb_cells(&r);
    let mut hit = false;
    let mut partial = false;
    let mut resume = "before";
    let mut survival_tick = None;
    for k in 0..700 {
        if !rigid_hit && matches!(k, 90 | 190 | 290) {
            let at = r.units[0].at;
            let y = if k == 90 { 18 } else { 6 };
            r.battle_order(1, Order::Ground([at[0], at[1] + y, at[2]]), None);
            resume = "ordered";
            save(&r, &config, dir, resume);
        }
        r.step();
        let u = &r.units[0];
        if k == 120 {
            save(&r, &config, dir, "active");
            resume = "active";
        }
        if !u.status.alive && (count_lost(&r, start) || k > 350) {
            assert!(!expect_survival, "expected a damaged live chassis");
            let before = save(&r, &config, dir, "break");
            check_replay(dir, &config, resume, &r);
            fs::copy(dir.join(format!("{resume}.bin")), dir.join("resume.bin")).unwrap();
            if expect_transfer {
                assert!(
                    u.body.solid_count() > 0 && before.values().any(|c| c.0 != 0),
                    "fixture must leave a shaped wreck to transfer"
                );
            }
            r.battle_order(1, Order::Hold, None);
            for i in 1..=180 {
                r.step();
                if matches!(i, 6 | 24 | 60 | 180) {
                    let after = save(&r, &config, dir, &format!("after-{i}"));
                    if expect_transfer {
                        assert_eq!(
                            r.units[0].body.solid_count(),
                            0,
                            "wreck still attached at +{i}"
                        );
                        assert_eq!(after.len(), before.len(), "wreck changed size at +{i}");
                        for (cell, state) in &before {
                            assert_eq!(
                                after.get(cell),
                                Some(state),
                                "wreck changed at {cell:?} at +{i}"
                            );
                        }
                    }
                }
            }
            check_replay(dir, &config, "after-6", &r);
            return;
        }
        let count = u.body.solid_count();
        if !hit && count < start {
            save(&r, &config, dir, "hit");
            hit = true;
        }
        if !partial && count * 100 <= start * 95 {
            save(&r, &config, dir, "partial");
            partial = true;
            if rigid_hit {
                assert!(r.battle_order(1, Order::Hold, None));
                survival_tick = Some(k + 24);
                resume = "held";
                save(&r, &config, dir, resume);
            }
        }
        if survival_tick == Some(k) {
            save(&r, &config, dir, "survival");
            check_replay(dir, &config, resume, &r);
        }
    }
    save(&r, &config, dir, "end");
    if expect_survival {
        assert!(partial && r.units[0].status.alive, "expected at least 5% chassis loss and a surviving core");
        if rigid_hit {
            assert!(r.units[0].detached > 0, "expected detached hull cells");
            let [nx, ny, _] = source.size.map(usize::from);
            let mut core = 0;
            for (i, code) in source.voxel_codes().map(Option::unwrap).enumerate() {
                if code & 15 == 2 {
                    assert!(r.units[0].body.vol.get(i % nx, i / nx % ny, i / nx / ny),
                            "lost core cell {i}");
                    core += 1;
                }
            }
            assert!(core > 0);
            println!("intact core={core}");
        } else {
            assert!(limb_cells(&r) < original_limbs, "expected damaged moving segments");
        }
        println!("segments {} -> {} gone {:?}", original_limbs, limb_cells(&r), r.units[0].seg_gone);
        check_replay(dir, &config, resume, &r);
        return;
    }
    panic!("subject survived the fixture");
}
