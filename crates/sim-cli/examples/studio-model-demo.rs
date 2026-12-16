//! Reproducible, game-native fixtures for the model-first experiment.
//! Run with scene.ron and a new output directory. No geometry or collision
//! state is edited here. The only inputs are regular orders and lab events.
use modding::{explosion::ExplosionConfig, range::RangeLayout};
use sim_core::blast::{battle::Order, BlastRange, SnapshotLimits};
use std::{fs, path::Path};

fn restore(config: &ExplosionConfig, data: &[u8]) -> BlastRange {
    BlastRange::restore_with_limits(config.clone(), data, SnapshotLimits::DEFAULT).unwrap()
}

fn save(r: &BlastRange, config: &ExplosionConfig, dir: &Path, name: &str) -> Vec<u8> {
    let data = r.snapshot();
    let loaded = restore(config, &data);
    assert_eq!(r.state_hash(), loaded.state_hash(), "reload {name}");
    for (a, b) in r.units.iter().zip(&loaded.units) {
        assert_eq!(a.body.vol.cols, b.body.vol.cols);
        assert_eq!(a.seg_frames, b.seg_frames);
        assert_eq!(a.seg_gone, b.seg_gone);
        assert_eq!(a.segment_dents(), b.segment_dents());
        for (u, v) in a.body.segments.iter().zip(&b.body.segments) {
            assert_eq!(u.body.vol.cols, v.body.vol.cols);
        }
    }
    fs::write(dir.join(format!("{name}.bin")), &data).unwrap();
    let u = &r.units[0];
    println!(
        "{name} tick={} hash={:016x} alive={} hull={} wheel={} dents={} chunks={}",
        r.tick,
        r.state_hash(),
        u.status.alive,
        u.body.solid_count(),
        u.body.segments[1].body.solid_count(),
        u.segment_dents().len(),
        r.matter
            .debris
            .fragments
            .iter()
            .filter(|f| f.chunk.is_some())
            .count()
    );
    data
}

fn replay(r: &mut BlastRange, config: &ExplosionConfig, frames: usize) {
    let mut again = restore(config, &r.snapshot());
    for _ in 0..frames {
        r.step();
        again.step();
    }
    assert_eq!(
        r.state_hash(),
        again.state_hash(),
        "replaying {} steps",
        frames
    );
}

fn check_hits(r: &BlastRange) {
    let u = &r.units[0];
    let def = &r.layout.as_ref().unwrap().unit_bodies[&0];
    let [nx, ny, nz] = def.size.map(usize::from);
    let pitch = usize::from(u.body.mm) / 100;
    let mut checked = 0;
    let mut solid = 0;
    for (i, c) in def.voxel_codes().enumerate() {
        let at = [i % nx, i / nx % ny, i / (nx * ny)];
        let occupied = c.unwrap() != 0;
        for sub in 0..pitch.pow(3) {
            let p = [sub % pitch, sub / pitch % pitch, sub / pitch.pow(2)];
            // Probe every 10 cm world cell, including all air in the wheel apertures.
            let v = u.pose.world(std::array::from_fn(|a| {
                fx::Fx::from_int(at[a] as i32)
                    .add(fx::Fx::from_ratio(2 * p[a] as i32 + 1, 2 * pitch as i32))
            }));
            let world = [v.x, v.y, v.z].map(|x| x.to_int_trunc());
            let hit = u.hit(world);
            assert_eq!(hit.is_some(), occupied, "rest hit {world:?} cell {at:?}");
            if let Some((part, local)) = hit {
                let origin = if part == 0 {
                    [0; 3]
                } else {
                    let a = &u.body.segments[part - 1].attach;
                    [
                        a.at.0 - i16::from(a.pivot.0),
                        a.at.1 - i16::from(a.pivot.1),
                        a.at.2 - i16::from(a.pivot.2),
                    ]
                    .map(|v| v as usize)
                };
                assert_eq!(at, std::array::from_fn(|k| local[k] + origin[k]));
                solid += 1;
            }
            checked += 1;
        }
    }
    assert_eq!(checked, nx * ny * nz * pitch.pow(3));
    println!(
        "physical hit checks {checked} occupied {solid} air {}",
        checked - solid
    );
}

/// Probe every layer in each moving wheel in its actual frame. A 10 cm
/// world query snaps to its cell centre, so classify that exact point. A
/// visible hole may never turn into a contact merely because the wheel turns.
fn wheel_contacts(r: &BlastRange, id: usize) -> [usize; 4] {
    use fx::Fx;
    use sim_core::damage::V3;
    let u = &r.units[id];
    let mut total = [0; 4];
    for (i, (seg, frame)) in u.body.segments.iter().zip(&u.seg_frames).enumerate() {
        let v = &seg.body.vol;
        let half = Fx::from_ratio(1, 2);
        let dims = [v.nx, v.ny, v.nz];
        let gone = u.seg_gone[i];
        for z in 0..v.nz {
            for x in 0..v.nx {
                for y in 0..v.ny {
                    let p = frame.world([x, y, z].map(|a| Fx::from_int(a.into()).add(half)));
                    let at = [p.x, p.y, p.z].map(|v| v.to_int_trunc());
                    let [a, b, c] = at.map(|a| Fx::from_int(a).add(half));
                    let local = frame.local(V3::new(a, b, c)).map(|d| d.raw() >> 32);
                    if (0..3).any(|k| local[k] < 0 || local[k] >= i64::from(dims[k])) {
                        continue;
                    }
                    let [px, py, pz] = local.map(|a| a as usize);
                    // The independent inverse transform must classify occlusion by
                    // the chassis before reaching the wheel. This is possible on the
                    // inner row under a fender, especially after world-grid snapping.
                    let root = u.pose.local(V3::new(a, b, c)).map(|d| d.raw() >> 32);
                    let body = &u.body.vol;
                    let inside = [body.nx, body.ny, body.nz]
                        .into_iter()
                        .zip(root)
                        .all(|(n, q)| q >= 0 && q < i64::from(n));
                    let [rx, ry, rz] = root.map(|d| d as usize);
                    let covered = inside && body.get(rx, ry, rz);
                    let exists = !gone && v.get(px, py, pz);
                    let expected = if covered {
                        Some((0, [rx, ry, rz]))
                    } else {
                        exists.then_some((i + 1, [px, py, pz]))
                    };
                    assert_eq!(
                        u.hit(at),
                        expected,
                        "unit {id} wheel {i} tick {} at {at:?}",
                        r.tick
                    );
                    if covered {
                        total[3] += 1;
                        continue;
                    }
                    total[usize::from(exists)] += 1;
                    if !exists
                        && u.authored_template().unwrap().segments[i]
                            .body
                            .vol
                            .get(px, py, pz)
                    {
                        total[2] += 1;
                    }
                }
            }
        }
    }
    total
}

/// Cast along the outside-in axis of the near wheel. At the two resolutions
/// the same world ray must reach the first occupied 10 cm sample. Never seed
/// an explosion in empty space or reuse a pose sampled before the range is ready.
fn rim_contact(r: &BlastRange, high: bool) -> ([i32; 3], [usize; 3]) {
    use fx::Fx;
    let u = &r.units[0];
    let frame = &u.seg_frames[1];
    let v = &u.body.segments[1].body.vol;
    let mm = i32::from(u.body.mm);
    let extent = i32::from(v.ny) * mm;
    let height = if high { extent - 200 } else { 200 };
    for d in (-400..i32::from(v.nz) * mm).step_by(50) {
        let v = frame.world([
            Fx::from_ratio(i32::from(v.nx), 2),
            Fx::from_ratio(height, mm),
            Fx::from_ratio(d, mm),
        ]);
        let at = [v.x, v.y, v.z].map(|a| a.to_int_trunc());
        if let Some((group, local)) = u.hit(at) {
            assert_eq!(group, 2, "outside ray must meet the chosen wheel first");
            assert_eq!(local[2], 0);
            assert_eq!(
                local[1] >= usize::from(u.body.segments[1].body.vol.ny) / 2,
                high
            );
            return (at, local);
        }
    }
    panic!("outer rim has no contact")
}

/// Export only a diagnostic mask for the offline viewer. It is measured on
/// the simulation, never used to construct the body, pack or checkpoints.
fn write_wheel_evidence(r: &BlastRange, dir: &Path, name: &str, at: [i32; 3], local: [usize; 3]) {
    let u = &r.units[0];
    let base = u.authored_template().unwrap();
    let current = &u.body.segments[1].body;
    let original = &base.segments[1];
    let a = original.attach;
    let origin = [
        a.at.0 - i16::from(a.pivot.0),
        a.at.1 - i16::from(a.pivot.1),
        a.at.2 - i16::from(a.pivot.2),
    ]
    .map(|v| usize::try_from(v).unwrap());
    let mut absent = vec![];
    let mut dents = vec![];
    let v = &original.body.vol;
    for z in 0..usize::from(v.nz) {
        for y in 0..usize::from(v.ny) {
            for x in 0..usize::from(v.nx) {
                if !v.get(x, y, z) {
                    continue;
                }
                let id = (x + origin[0])
                    + usize::from(base.vol.nx)
                        * ((y + origin[1]) + usize::from(base.vol.ny) * (z + origin[2]));
                if !current.vol.get(x, y, z) {
                    absent.push(id);
                    continue;
                }
                let work = u.seg_dent(1, [x, y, z]);
                if work > 0 {
                    let cost = sim_core::blast::unit_work(current, [x, y, z], &r.config).max(1);
                    dents.push([id, work as usize, cost as usize]);
                }
            }
        }
    }
    assert_eq!(
        current.solid_count() as usize + absent.len(),
        original.body.solid_count() as usize
    );
    assert_eq!(dents.len(), u.segment_dents().len());
    // Height is measured in millimetres in the impact frame, from the tyre
    // bottom. The mask will rotate with the segment on subsequent movement.
    let [x, y, z] = local;
    assert!(!current.vol.get(x, y, z) || u.seg_dent(1, local) > 0);
    let mm = usize::from(base.mm);
    let height = usize::from(original.body.vol.ny) * mm;
    let hit_id = (x + origin[0])
        + usize::from(base.vol.nx) * ((y + origin[1]) + usize::from(base.vol.ny) * (z + origin[2]));
    let mut heights: Vec<_> = absent
        .iter()
        .map(|&id| {
            let layer = id / usize::from(base.vol.nx) % usize::from(base.vol.ny);
            (layer - origin[1]) * mm + mm / 2
        })
        .collect();
    if heights.is_empty() {
        assert!(dents.iter().any(|d| d[0] == hit_id));
        heights.push(y * mm + mm / 2);
    } else {
        assert!(absent.contains(&hit_id));
    }
    let mean_mm = heights.iter().sum::<usize>() / heights.len();
    let interval = [
        *heights.iter().min().unwrap(),
        *heights.iter().max().unwrap(),
    ];
    let upper = name == "upper";
    assert_eq!(mean_mm >= height / 2, upper);
    assert!(
        heights
            .iter()
            .filter(|&&h| (h >= height / 2) == upper)
            .count()
            * 10
            >= heights.len() * 9
    );
    println!("{name} hit {at:?} -> {local:?} heights {interval:?} mean {mean_mm} mm");
    // A strong contact can also remove part of the chassis. Preserve
    // those hits separately instead of transferring them to the nearby rim.
    let wheel_loss = absent.len();
    let v = &base.vol;
    for z in 0..usize::from(v.nz) {
        for y in 0..usize::from(v.ny) {
            for x in 0..usize::from(v.nx) {
                if !v.get(x, y, z) {
                    continue;
                }
                let id = x + usize::from(v.nx) * (y + usize::from(v.ny) * z);
                if !u.body.vol.get(x, y, z) {
                    absent.push(id);
                    continue;
                }
                if let Some(&work) = u.dents.get(&[x as u8, y as u8, z as u8]) {
                    let cost = sim_core::blast::unit_work(&u.body, [x, y, z], &r.config).max(1);
                    dents.push([id, work as usize, cost as usize]);
                }
            }
        }
    }
    assert_eq!(
        u.body.solid_count() as usize + absent.len() - wheel_loss,
        base.solid_count() as usize
    );
    assert_eq!(dents.len(), u.dents.len() + u.segment_dents().len());
    let tick = r.tick;
    let hash = r.state_hash();
    let mm = base.mm;
    let before = original.body.solid_count();
    let height_mm = (at[1] - r.ground_level()) * 100;
    let info = format!(
        r#"{{"tick":{tick},"hash":"{hash:016x}","mm":{mm},"at":{at:?},"before":{before},"contactMm":{height_mm},"contactCell":{hit_id},"contactLocal":{local:?},"meanMm":{mean_mm},"rangeMm":{interval:?},"upper":{upper},"wheelLoss":{wheel_loss},"lost":{absent:?},"dents":{dents:?}}}"#
    );
    fs::write(dir.join(format!("{name}.json")), info).unwrap();
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let quick = args.get(3).is_some_and(|s| s == "--impacts");
    assert_eq!(
        args.len(),
        3 + usize::from(quick),
        "scene.ron and a fresh output directory [--impacts]"
    );
    let dir = Path::new(&args[2]);
    fs::create_dir(dir).unwrap();
    let config =
        ExplosionConfig::from_ron(&fs::read_to_string("data/explosion.ron").unwrap()).unwrap();
    let map = RangeLayout::from_ron(&fs::read_to_string(&args[1]).unwrap()).unwrap();
    assert_eq!(map.units.len(), 1);
    let mut r = BlastRange::with_layout(config.clone(), map.clone()).unwrap();
    check_hits(&r);
    let coarse = r.units[0].body.mm == 200;
    if !quick {
        let mut team = map.clone();
        for i in 0..8 {
            if i > 0 {
                team.units.push(map.units[0].clone());
                team.unit_bodies.insert(i, map.unit_bodies[&0].clone());
                team.unit_yaws.push(0);
            }
            team.unit_yaws[i] = 0;
            team.units[i].at = [110 + 97 * (i / 2) as i32, 80, 100 + 195 * (i % 2) as i32];
        }
        // Preserve a stationary opponent outside the seven circular paths.
        let mut race = team.clone();
        race.units[7].at = [451, 80, 454];
        race.units[7].allied = false;
        for (mut layout, name, count) in [
            (team.clone(), "fleet", 8),
            (race, "battle", 7),
            (team, "collision", 8),
        ] {
            let crash = name == "collision";
            if crash {
                for (i, u) in layout.units.iter_mut().enumerate() {
                    u.at[2] = 170 + 172 * (i % 2) as i32;
                }
            }
            let mut game = BlastRange::with_layout(config.clone(), layout).unwrap();
            if count == 8 {
                game.start_free_control().unwrap();
            } else {
                game.start_battle().unwrap();
            }
            for i in 0..count {
                let p = game.units[i].at;
                let turn = if crash && i % 2 != 0 { -1 } else { 1 };
                let aim = [p[0] + 40, p[1] + 24, p[2]];
                assert!(game.battle_order(
                    i,
                    Order::Pilot {
                        throttle: 1,
                        turn,
                        aim,
                        fire: false
                    },
                    None
                ));
            }
            let data = save(&game, &config, dir, name);
            let mut check = restore(&config, &data);
            let mut phases = vec![std::collections::BTreeSet::new(); count];
            let mut contacts = [0; 4];
            for step in 0..260 {
                game.step();
                check.step();
                if step + 1 == if crash { 100 } else { 260 } {
                    assert_eq!(game.state_hash(), check.state_hash());
                    fs::write(
                        dir.join(format!("{name}.hash")),
                        format!("{:016x}\n", game.state_hash()),
                    )
                    .unwrap();
                }
                if step % 4 == 0 {
                    for id in 0..count {
                        for (n, m) in contacts.iter_mut().zip(wheel_contacts(&game, id)) {
                            *n += m;
                        }
                    }
                }
                for (u, p) in game.units.iter().zip(&mut phases) {
                    p.insert(u.motion.wheel_phase());
                }
            }
            assert_eq!(game.state_hash(), check.state_hash());
            assert!(contacts[0] > 100 && contacts[1] > 100);
            if !crash {
                assert_eq!(contacts[2], 0);
            }
            println!(
                "{name} probes air={} wheel={} lost={} hull={}",
                contacts[0], contacts[1], contacts[2], contacts[3]
            );
            let changes: u64 = game.units.iter().map(|u| u.revision).sum();
            println!(
                "{name} / 260 ticks, wheel phases {:?}, changes {changes}, hash {:016x}",
                phases.iter().map(|s| s.len()).collect::<Vec<_>>(),
                game.state_hash()
            );
            if crash {
                assert!(changes > 0);
            } else {
                assert!(phases.iter().all(|s| s.len() > 100));
            }
        }
    }
    for _ in 0..180 {
        if r.world.queued() == 0 && r.tick >= 4 {
            break;
        }
        r.step();
    }
    let initial = save(&r, &config, dir, "intact");
    for (name, strength) in [
        ("dent", 40),
        ("chip", 80),
        ("breach", 180),
        ("rim", 1000),
        ("upper", 1000),
        ("split", 20000),
        ("wreck", 9800),
    ] {
        if !coarse && matches!(name, "wreck" | "split") {
            continue;
        }
        let mut r = restore(&config, &initial);
        let mut contact = None;
        let mut wait = 0;
        let at = loop {
            let at = match name {
                "split" => r.units[0].world_pos([10, 14, 13]),
                "wreck" => r.units[0].world_pos([5, 7, 13]),
                _ => {
                    let (at, local) = rim_contact(&r, name == "upper");
                    contact = Some(local);
                    at
                }
            };
            if r.scenario_charge(at, strength) {
                assert_eq!(r.impact, Some(at));
                break at;
            }
            assert!(wait < 180, "scenario charge was not accepted");
            wait += 1;
            r.step();
        };
        save(&r, &config, dir, &format!("{name}-start"));
        replay(&mut r, &config, 52);
        save(&r, &config, dir, name);
        if name == "wreck" {
            assert!(!r.units[0].status.alive);
            assert!(r.matter.debris.fragments.iter().any(|f| f.chunk.is_some()));
            replay(&mut r, &config, 140);
            save(&r, &config, dir, "remains");
            continue;
        }
        if name == "split" {
            continue;
        }
        let u = &r.units[0];
        let before = &u.authored_template().unwrap();
        let limb = &u.body.segments[1].body;
        assert!(u.status.alive);
        if strength <= 180 {
            assert!(
                u.body.vol.cols == before.vol.cols,
                "{name} modified the chassis"
            );
        }
        for i in [0, 2, 3] {
            assert_eq!(
                u.body.segments[i].body.vol.cols,
                before.segments[i].body.vol.cols
            );
        }
        write_wheel_evidence(&r, dir, name, at, contact.unwrap());
        let lost = before.segments[1].body.solid_count() - limb.solid_count();
        if !coarse {
            if name == "rim" {
                assert!(lost > 0);
            }
        } else if name == "dent" {
            assert_eq!(lost, 0);
            assert!(!u.segment_dents().is_empty());
        } else if name == "chip" {
            assert_eq!(lost, 1);
        } else {
            assert!(lost > 1);
        }
        let start = u.at;
        let phase = u.motion.wheel_phase();
        let left = limb.vol.cols.clone();
        let chassis = u.body.vol.cols.clone();
        let torso_dents = u.dents.clone();
        let dents = u.segment_dents().clone();
        assert!(r.battle_order(0, Order::Move, Some([106, 256])));
        save(&r, &config, dir, &format!("{name}-drive"));
        replay(&mut r, &config, 33);
        let u = &r.units[0];
        assert_ne!(u.at, start);
        assert_ne!(u.motion.wheel_phase(), phase);
        assert!(
            u.body.segments[1].body.vol.cols == left,
            "wheel changed after driving"
        );
        assert!(u.body.vol.cols == chassis, "chassis changed after driving");
        assert_eq!(u.dents, torso_dents);
        assert_eq!(u.segment_dents(), &dents);
        let hits = wheel_contacts(&r, 0);
        if name == "rim" {
            assert!(hits[2] > 0);
        }
        println!(
            "{name} after moving, formerly solid wheel probes now empty {}",
            hits[2]
        );
        save(&r, &config, dir, &format!("{name}-moved"));
    }
}
