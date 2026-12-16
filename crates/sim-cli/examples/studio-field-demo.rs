//! A headless game-to-presentation check for Studio rigid packs.
//! Only normal orders and the built-in scenario charge can change a range.
use fx::Fx;
use modding::{explosion::ExplosionConfig, range::RangeLayout};
use sim_core::{
    blast::{battle::Order, BlastRange, RangeUnit, SnapshotLimits},
    damage::{Frame, V3},
};
use std::{collections::BTreeSet, fs, path::Path};

type Local = [usize; 3];
type World = [i32; 3];

fn world(p: V3) -> World {
    [p.x, p.y, p.z].map(|v| v.to_int_trunc())
}
fn frame(u: &RangeUnit, g: usize) -> Frame {
    if g == 0 {
        u.pose
    } else {
        u.seg_frames[g - 1]
    }
}
fn origin(u: &RangeUnit, g: usize) -> World {
    if g == 0 {
        return [0; 3];
    }
    let a = &u.body.segments[g - 1].attach;
    let parent = usize::from(a.parent);
    assert!(parent < g);
    let base = origin(u, parent);
    let at = [a.at.0, a.at.1, a.at.2];
    let pivot = [a.pivot.0, a.pivot.1, a.pivot.2];
    [0, 1, 2].map(|i| base[i] + i32::from(at[i]) - i32::from(pivot[i]))
}

fn cells(u: &RangeUnit, g: usize, pristine: bool) -> BTreeSet<Local> {
    let b = if pristine {
        u.authored_template().unwrap().as_ref()
    } else {
        &u.body
    };
    let v = if g == 0 {
        &b.vol
    } else {
        &b.segments[g - 1].body.vol
    };
    let mut result = BTreeSet::new();
    for x in 0..usize::from(v.nx) {
        for y in 0..usize::from(v.ny) {
            for z in 0..usize::from(v.nz) {
                if v.get(x, y, z) {
                    result.insert([x, y, z]);
                }
            }
        }
    }
    result
}

/// Reassemble the local grids right back into the published grid. Check
/// *every* empty coordinate as well as solid cell, role and finish.
fn source_grid(r: &BlastRange) {
    let u = &r.units[0];
    let original = &r.layout.as_ref().unwrap().unit_bodies[&0];
    let [nx, ny, nz] = original.size.map(usize::from);
    let mut codes = vec![0; nx * ny * nz];
    for g in 0..=u.body.segments.len() {
        let base = origin(u, g);
        if g > 0 && u.body.segments[g - 1].attach.parent == 0 {
            assert!(!u.segment_mounts(g - 1).is_empty(), "unmounted group {g}");
        }
        let b = if g == 0 {
            &u.body
        } else {
            &u.body.segments[g - 1].body
        };
        for p in cells(u, g, false) {
            let [x, y, z] = [0, 1, 2].map(|k| (p[k] as i32 + base[k]) as usize);
            assert!(x < nx && y < ny && z < nz);
            let dst = &mut codes[x + nx * (y + ny * z)];
            assert_eq!(*dst, 0, "overlap in grid at {x},{y},{z}");
            let [a, b0, c] = p;
            *dst = b.finish_at(a, b0, c) * 16 + b.part_at(a, b0, c) as u8 + 1;
        }
    }
    let count = codes.iter().filter(|v| **v != 0).count();
    for (i, c) in original.voxel_codes().enumerate() {
        assert_eq!(codes[i], c.unwrap(), "source grid {i}");
    }
    println!(
        "rest grid {} codes {count} solid, {} rigid groups",
        codes.len(),
        u.body.segments.len() + 1
    );
}

/// Use an independent inverse transform and first-solid ordering. The actual
/// query is addressed at a ten-centimetre world cell centre, also mid-stride.
fn expected(u: &RangeUnit, w: World) -> Option<(usize, Local)> {
    let [x, y, z] = w.map(|a| Fx::from_int(a).add(Fx::from_ratio(1, 2)));
    for g in 0..=u.body.segments.len() {
        if g > 0 && u.seg_gone[g - 1] {
            continue;
        }
        let v = if g == 0 {
            &u.body.vol
        } else {
            &u.body.segments[g - 1].body.vol
        };
        let p = frame(u, g).local(V3::new(x, y, z)).map(|k| k.raw() >> 32);
        if [v.nx, v.ny, v.nz]
            .into_iter()
            .zip(p)
            .all(|(n, k)| k >= 0 && k < i64::from(n))
        {
            let p = p.map(|k| k as usize);
            if v.get(p[0], p[1], p[2]) {
                return Some((g, p));
            }
        }
    }
    None
}

fn probes(u: &RangeUnit, step: usize) -> [usize; 2] {
    let mut counts = [0; 2];
    for g in 0..=u.body.segments.len() {
        let v = if g == 0 {
            &u.body.vol
        } else {
            &u.body.segments[g - 1].body.vol
        };
        let pose = frame(u, g);
        let n = usize::from(v.nx) * usize::from(v.ny) * usize::from(v.nz);
        for id in (0..n).step_by(step) {
            let j = id / usize::from(v.nx);
            let p = [
                id % usize::from(v.nx),
                j % usize::from(v.ny),
                j / usize::from(v.ny),
            ];
            let w = world(pose.world(p.map(|v| Fx::from_ratio(2 * v as i32 + 1, 2))));
            let hit = u.hit(w);
            assert_eq!(hit, expected(u, w), "g{g} {p:?} at {w:?}");
            counts[usize::from(hit.is_some())] += 1;
        }
    }
    counts
}

fn load(config: &ExplosionConfig, data: &[u8]) -> BlastRange {
    BlastRange::restore_with_limits(config.clone(), data, SnapshotLimits::DEFAULT).unwrap()
}

fn save(r: &BlastRange, out: &Path, name: &str) {
    let bytes = r.snapshot();
    let other = load(&r.config, &bytes);
    assert_eq!(r.state_hash(), other.state_hash(), "reload {name}");
    for (u, v) in r.units.iter().zip(&other.units) {
        assert_eq!(u.seg_frames, v.seg_frames);
        assert_eq!(u.seg_gone, v.seg_gone);
        assert_eq!(u.segment_dents(), v.segment_dents());
        assert_eq!(u.body.vol.cols, v.body.vol.cols);
        for (a, b) in u.body.segments.iter().zip(&v.body.segments) {
            assert_eq!(a.body.vol.cols, b.body.vol.cols);
        }
    }
    fs::write(out.join(format!("{name}.bin")), bytes).unwrap();
    let u = &r.units[0];
    println!(
        "{name} tick {} {:016x} at {:?}, alive {} gone {} rev {}",
        r.tick,
        r.state_hash(),
        u.at,
        u.status.alive,
        u.seg_gone.iter().filter(|v| **v).count(),
        u.revision
    );
}

fn pilot(r: &mut BlastRange, turn: i8) {
    assert!(r.battle_order(
        0,
        Order::Pilot {
            throttle: 1,
            turn,
            aim: [128, 90, 256],
            fire: false
        },
        None
    ));
}

/// Find the first *occupied* cell under a ray cast from outside the
/// running gear, rather than a fixed location in an unposed bounding box.
fn ray(u: &RangeUnit, group: usize, floor: i32) -> (World, Local) {
    let target = cells(u, group, false);
    let mut choices = Vec::new();
    let a = frame(u, group);
    let vol = &u.body.segments[group - 1].body.vol;
    let cx = i32::from(vol.nx);
    let cy = if u.body.rear_trailer {
        4
    } else if u.body.wheel_radius > 0 {
        400 / i32::from(u.body.mm)
    } else {
        i32::from(vol.ny)
    };
    for p in target {
        let [x, y, z] = p.map(|k| k as i32);
        let d = if u.body.wheel_radius > 0 {
            // Aim below the axle in the *current* world frame. A low
            // template row can be at the top after half a revolution.
            let w = a.world(p.map(|k| Fx::from_ratio(2 * k as i32 + 1, 2)));
            let dx = mm(w.sub(a.base).dot(u.pose.x)) / 10;
            let dy = mm(w.y.sub(Fx::from_int(floor))) / 10 - 20;
            dx * dx + 4 * dy * dy + z * z
        } else {
            (2 * x + 1 - cx).pow(2) + 4 * (2 * y + 1 - cy).pow(2) + z * z
        };
        choices.push((d, p));
    }
    choices.sort_unstable();
    for (_, p) in choices.into_iter().take(128) {
        let end = world(a.world(p.map(|v| Fx::from_ratio(2 * v as i32 + 1, 2))));
        // Direction along the camera-side wheel axis, sampled every half
        // world cell. Never jump through a foreground attachment.
        for n in (0..=256).rev() {
            let [x, y, z] = end.map(|v| Fx::from_int(v).add(Fx::from_ratio(1, 2)));
            let at = world(V3::new(x, y, z).sub(u.pose.z.scale(Fx::from_ratio(n, 2))));
            if at[1] < floor {
                break;
            }
            if let Some((g, q)) = u.hit(at) {
                if g == group {
                    return (at, q);
                }
                break;
            }
        }
    }
    panic!("cannot see group {group}")
}

fn advance(r: &mut BlastRange, ticks: usize) {
    let mut again = load(&r.config, &r.snapshot());
    for _ in 0..ticks {
        r.step();
        again.step();
    }
    assert_eq!(r.state_hash(), again.state_hash(), "game replay {ticks}");
}

// Record the actual first appearance and travel of every multi-cell piece.
// A frame change or a projection glitch cannot explain a jump here.
fn trajectory(r: &BlastRange, out: &Path, name: &str) {
    use std::{collections::BTreeMap, fmt::Write};
    let mut trial = load(&r.config, &r.snapshot());
    let mut last = BTreeMap::new();
    let mut travelled = 0;
    let mut peak = 0;
    let mut bad = 0;
    let mut csv = String::from("step,id,part,cells,step_mm,speed_mm,x,y,z,resting\n");
    let limit = trial.matter.tuning.max_speed_mm_s as i32 / sim_core::TICKS_PER_SECOND;
    for age in 1..=52 {
        trial.step();
        for f in &trial.matter.debris.fragments {
            let Some(c) = &f.chunk else { continue };
            let source = last.insert(f.id, f.position).unwrap_or(c.centre);
            let d = mm(f.position.sub(source).len_sq().sqrt());
            let speed = mm(f.velocity.len_sq().sqrt());
            let [x, y, z] = world(f.position);
            let part = c.segment.map_or(0, |s| s + 1);
            if d > 0 {
                travelled += 1;
            }
            peak = peak.max(d);
            bad += usize::from(d > limit + 1);
            writeln!(
                csv,
                "{age},{},{part},{},{d},{speed},{x},{y},{z},{}",
                f.id, f.count, f.resting
            )
            .unwrap();
        }
    }
    fs::write(out.join(format!("{name}-flight.csv")), csv).unwrap();
    println!(
        "{name} paths {} moves {travelled} peak {peak}/{limit} mm excess {bad}",
        last.len()
    );
}

fn advance_damaged(r: &mut BlastRange, out: &Path, g: usize, struck: Local) {
    let mut again = load(&r.config, &r.snapshot());
    let before = frame(&r.units[0], g);
    let pivot = before
        .world(struck.map(|k| Fx::from_ratio(2 * k as i32 + 1, 2)))
        .y;
    let wheel = r.units[0].body.wheel_radius > 0;
    let gone = !cells(&r.units[0], g, false).contains(&struck);
    let mut half = None;
    for t in 1..=60 {
        r.step();
        again.step();
        let u = &r.units[0];
        let f = frame(u, g);
        let point = f.world(struck.map(|k| Fx::from_ratio(2 * k as i32 + 1, 2)));
        if gone {
            assert_ne!(u.hit(world(point)), Some((g, struck)), "ghost at {t}");
        }
        if wheel && half.is_none() && f.x.dot(u.pose.x) < Fx::from_ratio(-96, 100) {
            assert!(
                point.y.sub(pivot) > Fx::from_int(15),
                "bottom damage must turn up"
            );
            println!(
                "rotation {t} ticks local {struck:?} height change {} mm",
                mm(point.y.sub(pivot))
            );
            half = Some(r.snapshot());
        }
    }
    assert_eq!(r.state_hash(), again.state_hash());
    if wheel {
        save(&load(&r.config, &half.unwrap()), out, "rolled");
    }
}

fn inventory(r: &BlastRange, out: &Path, name: &str) {
    use std::fmt::Write;
    let u = &r.units[0];
    let mut all: Vec<_> = (0..=u.body.segments.len())
        .map(|g| cells(u, g, true))
        .collect();
    let original = all.iter().map(|v| v.len()).sum::<usize>();
    let mut live = 0;
    for (g, source) in all.iter_mut().enumerate() {
        for p in cells(u, g, false) {
            assert!(source.remove(&p));
            live += 1;
        }
    }
    let mut report =
        String::from("id,group,count,x0,y0,z0,x1,y1,z1,bornX,bornY,bornZ,nowX,nowY,nowZ,settled\n");
    let mut sections = 0;
    let mut reused = 0;
    let mut singles = 0;
    let mut flying = 0;
    for f in &r.matter.debris.fragments {
        if let Some(c) = &f.chunk {
            assert_eq!(c.template, 0);
            let g = c.segment.map_or(0, |i| usize::from(i) + 1);
            let (mut lo, mut hi) = ([255; 3], [0; 3]);
            assert_eq!(f.count as usize, c.cells.len());
            for p in &c.cells {
                assert!(
                    all[g].remove(&p.map(usize::from)),
                    "counterfeit or duplicate fragment {} group {g} cell {p:?}",
                    f.id
                );
                for i in 0..3 {
                    lo[i] = lo[i].min(p[i]);
                    hi[i] = hi[i].max(p[i]);
                }
            }
            sections += 1;
            reused += c.cells.len();
            flying += usize::from(!f.resting);
            write!(report, "{},{g},{}", f.id, f.count).unwrap();
            for a in lo.into_iter().chain(hi) {
                write!(report, ",{a}").unwrap();
            }
            for a in world(c.centre).into_iter().chain(world(f.position)) {
                write!(report, ",{a}").unwrap();
            }
            writeln!(report, ",{}", f.resting).unwrap();
        } else if f.paint.is_some() {
            singles += f.count as usize;
        }
    }
    fs::write(out.join(format!("{name}.csv")), report).unwrap();
    assert_eq!(
        singles, 0,
        "a Studio chip lost its source cell and frame in {name}"
    );
    assert!(
        all.iter().all(BTreeSet::is_empty),
        "unclaimed cells after {name}"
    );
    assert_eq!(
        original,
        live + reused + singles,
        "missing or duplicate matter in {name}"
    );
    println!("inventory {original} live {live} parts {sections} flying {flying} in_parts {reused} chips {singles} balance {}", original as isize-(live+reused+singles) as isize);
}

// Flat proving-ground clearance in millimetres. Use all eight corners,
// including tread edges tilted by suspension and articulation.
fn soles(u: &RangeUnit) -> Vec<(usize, Local, usize)> {
    let n = u.body.segments.len();
    let mut result = Vec::new();
    for g in 0..=n {
        if (n == 4 && g == 0) || (n == 12 && (g == 0 || g % 3 != 0)) {
            continue;
        }
        let offset = origin(u, g);
        for p in cells(u, g, false) {
            if n == 1 && p[1] > 4 {
                continue;
            }
            let lane = match n {
                1 => 2 * g + usize::from(offset[2] + p[2] as i32 >= i32::from(u.body.vol.nz) / 2),
                4 => g - 1,
                12 => g / 3 - 1,
                _ => unreachable!(),
            };
            result.push((g, p, lane));
        }
    }
    result
}

fn mm(d: Fx) -> i32 {
    d.mul(Fx::from_int(100)).to_int_trunc()
}

fn contact_profile(r: &BlastRange, parts: &[(usize, Local, usize)]) -> [i32; 4] {
    let u = &r.units[0];
    let mut min = [i32::MAX; 4];
    let floor = Fx::from_int(r.ground_level());
    for &(g, p, lane) in parts {
        let f = frame(u, g);
        let w = f.world(p.map(|k| Fx::from_ratio(k as i32 * 2 + 1, 2)));
        let radius =
            f.x.y
                .abs()
                .add(f.y.y.abs())
                .add(f.z.y.abs())
                .div(f.scale)
                .mul(Fx::from_ratio(1, 2));
        min[lane] = min[lane].min(mm(w.y.sub(radius).sub(floor)));
    }
    assert!(min.iter().all(|&y| y != i32::MAX));
    min
}

/// First damage one moving assembly, turn it, save and reload, then
/// transfer the damaged assembly into a separate physical fragment.
fn carry_damage(r: &BlastRange, out: &Path, group: usize) {
    let source = &r.units[0];
    let intact = cells(source, group, true);
    let remaining = cells(source, group, false);
    let missing: BTreeSet<_> = intact.difference(&remaining).copied().collect();
    let dents = source.segment_dents().clone();
    assert!(!missing.is_empty() || !dents.is_empty());
    let last_id = r
        .matter
        .debris
        .fragments
        .iter()
        .map(|f| f.id)
        .max()
        .unwrap_or(0);
    let mut trial = load(&r.config, &r.snapshot());
    let (at, _) = core(&trial.units[0]);
    assert!(trial.scenario_charge(at, 9800));
    save(&trial, out, "carried-start");
    advance(&mut trial, 52);
    save(&trial, out, "carried");
    inventory(&trial, out, "carried");
    let mut retained = 0;
    let mut transferred = 0;
    for f in &trial.matter.debris.fragments {
        let Some(c) = &f.chunk else { continue };
        if f.id <= last_id || c.segment.map(|s| usize::from(s) + 1) != Some(group) {
            continue;
        }
        for &p in &c.cells {
            assert!(remaining.contains(&p.map(usize::from)), "resurrected {p:?}");
            transferred += 1;
            if let Some(&work) = dents.get(&((group - 1) as u8, p)) {
                assert!(
                    c.dents.get(&p).copied().unwrap_or(0) >= u64::from(work),
                    "lost dent {p:?}"
                );
                retained += 1;
            }
        }
    }
    assert!(trial.units[0].seg_gone[group - 1]);
    assert!(transferred > 0);
    println!("carried group {group} missing {} surviving {transferred} previous dents {} retained {retained}", missing.len(),dents.len());
}

fn core(u: &RangeUnit) -> (World, Local) {
    let mut core: Vec<_> = cells(u, 0, true)
        .into_iter()
        .filter(|&[x, y, z]| u.body.part_at(x, y, z) as u8 == 1)
        .collect();
    core.sort();
    let cell = core[core.len() / 2];
    (u.world_pos(cell), cell)
}

// Compare the arc swept by actual tyre axes with the signed travel measured
// at each wheel centre. This uses only the world frames available to picking.
// It deliberately does not read the steering input or locomotion phase.
#[derive(Clone, Copy)]
struct Drum {
    centre: V3,
    direction: V3,
    angle: i32,
}
impl Drum {
    fn at(u: &RangeUnit, i: usize) -> Self {
        let f = u.seg_frames[i];
        let mut centre = f.centre;
        centre[2] = Fx::from_ratio(i32::from(u.body.segments[i].body.vol.nz), 2);
        let angle = fx::angle::atan2(f.y.dot(u.pose.x).raw(), f.x.dot(u.pose.x).raw());
        Self {
            centre: f.world(centre),
            direction: u.pose.x,
            angle,
        }
    }
}

fn wheel_trace(start: &BlastRange, out: &Path) {
    use std::fmt::Write;
    let mut r = load(&start.config, &start.snapshot());
    let mut prev: [Drum; 4] = std::array::from_fn(|i| Drum::at(&r.units[0], i));
    let mut delta = [Fx::ZERO; 4];
    let mut actual = [Fx::ZERO; 4];
    let mut most = [0; 4];
    let mut worst = [0; 4];
    let mut lines = String::from("step,corner,axle_mm,tread_mm,difference_mm,total_mm\n");
    let mut phases = BTreeSet::new();
    let mut backward = 0;
    for (index, (throttle, turn, count)) in [
        (1, 1, 60),
        (1, 0, 20),
        (1, -1, 50),
        (-1, 0, 46),
        (-1, 1, 44),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(r.battle_order(
            0,
            Order::Pilot {
                throttle,
                turn,
                aim: [128, 90, 256],
                fire: false
            },
            None
        ));
        for n in 0..count {
            r.step();
            if n == count / 2 {
                r = load(&r.config, &r.snapshot());
            }
            let u = &r.units[0];
            let radius = Fx::from_ratio(i32::from(u.body.wheel_radius) * i32::from(u.body.mm), 100);
            let mut sum = Fx::ZERO;
            for (i, p) in prev.iter_mut().enumerate() {
                let d = Drum::at(u, i);
                let heading = p.direction.add(d.direction);
                let distance = d
                    .centre
                    .sub(p.centre)
                    .dot(heading)
                    .div(heading.len_sq().sqrt());
                let angle = fx::angle::diff(d.angle, p.angle);
                let arc = radius.mul(Fx::from_ratio(angle * 710, 113 * fx::angle::FULL));
                let gap = arc.sub(distance);
                actual[i] = actual[i].add(distance);
                delta[i] = delta[i].add(gap);
                worst[i] = worst[i].max(mm(gap.abs()));
                most[i] = most[i].max(mm(delta[i].abs()));
                sum = sum.add(distance);
                writeln!(
                    lines,
                    "{},{i},{},{},{},{}",
                    r.tick,
                    mm(distance),
                    mm(arc),
                    mm(gap),
                    mm(delta[i])
                )
                .unwrap();
                *p = d;
            }
            phases.insert(fx::angle::diff(prev[0].angle, prev[2].angle));
            backward += usize::from(index >= 3 && sum < Fx::ZERO);
        }
    }
    fs::write(out.join("roll.csv"), lines).unwrap();
    assert!(phases.len() > 80 && backward > 30);
    assert!(
        worst.iter().all(|&mm| mm < 12) && most.iter().all(|&mm| mm < 45),
        "wheel mismatch per-step {worst:?} total {most:?} mm"
    );
    println!("roll variation {} reversing {} worst step {worst:?} mm peak signed error {most:?} mm displacement {:?} mm",phases.len(),backward,actual.map(mm));
}

/// Record the original cell keys and centre of every vehicle fragment.
/// Output uses millimetres. Times are integer ticks from the paired save.
fn trace(config: &ExplosionConfig, from: &Path, until: &Path, output: &Path) {
    use std::{collections::BTreeMap, fmt::Write};
    struct Part {
        group: usize,
        keys: Vec<usize>,
        path: Vec<[i32; 5]>,
    }
    let mut trial = load(config, &fs::read(from).unwrap());
    let last = load(config, &fs::read(until).unwrap());
    let duration = last.tick.checked_sub(trial.tick).unwrap();
    assert!((1..=600).contains(&duration));
    assert_eq!(trial.units.len(), 1);
    source_grid(&trial);
    let [nx, ny, nz] = trial.layout.as_ref().unwrap().unit_bodies[&0]
        .size
        .map(usize::from);
    let u = &trial.units[0];
    let offsets: Vec<_> = (0..=u.body.segments.len()).map(|g| origin(u, g)).collect();
    let key = |g: usize, p: Local| {
        let [x, y, z] = [0, 1, 2].map(|i| (offsets[g][i] + p[i] as i32) as usize);
        assert!(x < nx && y < ny && z < nz);
        x + nx * (y + ny * z)
    };
    let mut sources = BTreeSet::new();
    for g in 0..offsets.len() {
        for p in cells(u, g, true) {
            assert!(sources.insert((g, key(g, p))));
        }
    }
    let original = sources.len();
    let sample = |t: i32, p: V3, resting: bool| [t, mm(p.x), mm(p.y), mm(p.z), i32::from(resting)];
    let mut parts = BTreeMap::new();
    let mut droplets = BTreeSet::new();
    let mut melted = Vec::new();
    let limit = trial.matter.tuning.max_speed_mm_s as i32 / sim_core::TICKS_PER_SECOND;
    let mut peak = 0;
    for t in 1..=duration as i32 {
        trial.step();
        let mut visible = 0;
        let mut new_liquid = 0;
        for f in &trial.matter.debris.fragments {
            let Some(c) = &f.chunk else {
                // A thermal phase change creates liquid instead of a solid
                // section. Never count unrelated soil as vehicle material.
                if f.paint.is_some() && droplets.insert(f.id) {
                    assert!(
                        trial.matter.debris.molten_heat(f.id).is_some(),
                        "unattributed solid material {}",
                        f.id
                    );
                    new_liquid += f.count as usize;
                }
                continue;
            };
            visible += 1;
            assert_eq!(c.template, 0);
            let group = c.segment.map_or(0, |i| usize::from(i) + 1);
            let keys = || c.cells.iter().map(|p| key(group, p.map(usize::from)));
            let part = parts.entry(f.id).or_insert_with(|| {
                let keys: Vec<_> = keys().collect();
                for &k in &keys {
                    assert!(sources.remove(&(group, k)), "foreign or duplicate cell");
                }
                Part {
                    group,
                    keys,
                    path: vec![sample(t - 1, c.centre, false)],
                }
            });
            assert_eq!(group, part.group);
            assert_eq!(part.keys.len(), f.count as usize);
            assert!(keys().eq(part.keys.iter().copied()));
            let after = sample(t, f.position, f.resting);
            let before = part.path.last().unwrap();
            if after[1..] != before[1..] {
                let sq = (1..=3)
                    .map(|i| i64::from(after[i] - before[i]).pow(2))
                    .sum::<i64>();
                // Each recorded coordinate is quantized to a whole millimetre.
                assert!(
                    sq <= i64::from(limit + 2).pow(2),
                    "jump in part {} at {t}",
                    f.id
                );
                peak = peak.max(sq.isqrt());
                part.path.push(after);
            }
        }
        assert_eq!(visible, parts.len(), "fragment lost at step {t}");
        if new_liquid > 0 {
            let mut lost = sources.clone();
            for g in 0..offsets.len() {
                for p in cells(&trial.units[0], g, false) {
                    assert!(lost.remove(&(g, key(g, p))));
                }
            }
            assert_eq!(lost.len(), new_liquid, "missing material at {t}");
            for (g, k) in lost {
                assert!(sources.remove(&(g, k)));
                melted.push([t as usize, g, k]);
            }
        }
    }
    assert_eq!(
        trial.state_hash(),
        last.state_hash(),
        "{} replay",
        from.display()
    );
    let on_vehicle = sources.len();
    for g in 0..offsets.len() {
        for p in cells(&trial.units[0], g, false) {
            assert!(sources.remove(&(g, key(g, p))));
        }
    }
    assert!(sources.is_empty(), "unclaimed material");
    let mut json = format!(
        r#"{{"ticks":{duration},"cells":{original},"remaining":{on_vehicle},"peak":{peak},"melted":{melted:?},"pieces":["#
    );
    for (i, (id, p)) in parts.iter().enumerate() {
        if i != 0 {
            json.push(',');
        }
        write!(
            json,
            r#"{{"id":{id},"group":{},"keys":{:?},"path":{:?}}}"#,
            p.group, p.keys, p.path
        )
        .unwrap();
    }
    json.push_str("]}\n");
    fs::write(output, json).unwrap();
    println!(
        "{} ticks {duration} objects {} cells {} max step {peak} mm",
        output.display(),
        parts.len(),
        original - on_vehicle - melted.len()
    );
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let config =
        ExplosionConfig::from_ron(&fs::read_to_string("data/explosion.ron").unwrap()).unwrap();
    if args[0] == "--trace" {
        assert!(
            args.len() > 3 && (args.len() - 1) % 3 == 0,
            "--trace start.bin end.bin pieces.json [...]"
        );
        for group in args[1..].chunks_exact(3) {
            trace(
                &config,
                Path::new(&group[0]),
                Path::new(&group[1]),
                Path::new(&group[2]),
            );
        }
        return;
    }
    if args[0] == "--verify" {
        assert!(
            args.len() > 2 && args.len() % 2 == 1,
            "--verify snapshot.bin HEX [snapshot.bin HEX] ..."
        );
        for pair in args[1..].chunks_exact(2) {
            let bytes = fs::read(&pair[0]).unwrap();
            let mut r = load(&config, &bytes);
            let hash = r.state_hash();
            assert_eq!(format!("{hash:016x}"), pair[1], "legacy {}", pair[0]);
            let pose = r.units[0].seg_frames.clone();
            let mut again = load(&config, &r.snapshot());
            assert_eq!(pose, again.units[0].seg_frames);
            for _ in 0..15 {
                r.step();
                again.step();
            }
            assert_eq!(r.state_hash(), again.state_hash());
            println!("verified {} {hash:016x} plus 15 steps", pair[0]);
        }
        return;
    }
    let out = Path::new(&args[1]);
    fs::create_dir(out).unwrap();
    let layout = RangeLayout::from_ron(&fs::read_to_string(&args[0]).unwrap()).unwrap();
    let mut r = BlastRange::with_layout(config.clone(), layout).unwrap();
    assert_eq!(r.units.len(), 1);
    source_grid(&r);
    let count = r.units[0].body.segments.len();
    let pads = soles(&r.units[0]);
    let group = match count {
        12 => 5,
        4 => 2,
        1 => 1,
        _ => panic!("unsupported rig"),
    };
    for _ in 0..31 {
        r.step();
    }
    if count == 4 {
        wheel_trace(&r, out);
    }
    if args.iter().any(|arg| arg == "--roll-only") {
        return;
    }
    let init = r.snapshot();
    let rest = contact_profile(&r, &pads);
    let mut clearance = Vec::from([rest]);
    let mut angle = 0i64;
    let mut yaw = Vec::new();
    assert!(rest.iter().all(|d| d.abs() <= 1));
    let mut checked = probes(&r.units[0], 1);
    save(&r, out, "intact");
    pilot(&mut r, 1);
    save(&r, out, "turn");
    let mut other = load(&r.config, &r.snapshot());
    let mut poses = vec![BTreeSet::new(); count];
    let mut turn = None;
    let mut best = 0;
    for i in 1..=180 {
        if i == 68 || i == 96 || i == 150 {
            let turn = if i == 96 { -1 } else { 0 };
            pilot(&mut r, turn);
            pilot(&mut other, turn);
        }
        r.step();
        other.step();
        let u = &r.units[0];
        let mut delta = 0;
        for (frame, set) in u.seg_frames.iter().zip(&mut poses) {
            let base = u.pose.local(frame.base);
            let p = [
                base[0],
                base[1],
                base[2],
                frame.x.dot(u.pose.x),
                frame.x.dot(u.pose.z),
                frame.y.dot(u.pose.x),
            ];
            set.insert(p.map(|v| v.raw() >> 23));
            delta += p[4].abs().raw() >> 18;
        }
        let s = u.seg_frames[0].x.dot(u.pose.z).abs().raw();
        angle = angle.max((s * 1000) >> 32);
        yaw.push((u.seg_frames[0].x.dot(u.pose.z).raw() * 1000) >> 32);
        clearance.push(contact_profile(&r, &pads));
        if i % 12 == 0 {
            let hits = probes(u, 7);
            for j in 0..2 {
                checked[j] += hits[j];
            }
        }
        if (delta > best || turn.is_none()) && (28..=95).contains(&i) {
            best = delta;
            turn = Some(r.snapshot());
        }
    }
    assert_eq!(r.state_hash(), other.state_hash());
    println!(
        "180 turn ticks, distinct poses {:?} checked air={} solid={}",
        poses.iter().map(|v| v.len()).collect::<Vec<_>>(),
        checked[0],
        checked[1]
    );
    let low = clearance.iter().flatten().min().unwrap();
    let high = clearance.iter().flatten().max().unwrap();
    let max_gap = clearance
        .iter()
        .map(|p| p.iter().min().unwrap())
        .max()
        .unwrap();
    println!("sole min, max and all clear {low} {high} {max_gap} mm rest {rest:?}, transverse sine {angle}/1000");
    let mut report = String::from("step,a_mm,b_mm,c_mm,d_mm\n");
    for (i, [a, b, c, d]) in clearance.iter().enumerate() {
        use std::fmt::Write;
        writeln!(report, "{i},{a},{b},{c},{d}").unwrap();
    }
    fs::write(out.join("contact.csv"), report).unwrap();
    if count == 1 {
        println!(
            "hinge sine series {:?} distinct {}",
            yaw.iter().step_by(9).collect::<Vec<_>>(),
            poses[0].len()
        );
        assert!(yaw.iter().any(|&v| v > 100) && yaw.iter().any(|&v| v < -100));
        assert!(poses[0].len() > 12);
    }
    save(&r, out, "turn-end");
    let mid = turn.unwrap();
    save(&load(&config, &mid), out, "pivot");
    for (name, start, strength) in [
        ("edge", &init, 180),
        ("motion", &mid, 180),
        ("tear", &init, 1200),
        ("wreck", &init, 9800),
        ("moving-wreck", &mid, 9800),
    ] {
        let mut r = load(&config, start);
        let u = &r.units[0];
        let wreck = name.ends_with("wreck");
        let (at, local) = if wreck {
            core(u)
        } else {
            ray(u, group, r.ground_level())
        };
        let g = if wreck { 0 } else { group };
        assert_eq!(u.hit(at), Some((g, local)));
        let before = cells(u, g, true);
        println!("{name} ray {at:?} -> g{g} {local:?}");
        assert!(r.scenario_charge(at, strength));
        save(&r, out, &format!("{name}-start"));
        trajectory(&r, out, name);
        if name == "wreck" {
            let mut rows = String::new();
            for tick in 1..=6 {
                use std::fmt::Write;
                advance(&mut r, 1);
                let u = &r.units[0];
                let live = (0..=count).map(|g| cells(u, g, false).len()).sum::<usize>();
                let sections = r
                    .matter
                    .debris
                    .fragments
                    .iter()
                    .filter_map(|f| f.chunk.as_ref())
                    .collect::<Vec<_>>();
                let details = sections
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.cells.len() >= 80)
                    .map(|(i, c)| {
                        format!("{i}:{}@{}", c.cells.len(), c.segment.map_or(0, |i| i + 1))
                    })
                    .collect::<Vec<_>>();
                writeln!(
                    rows,
                    "{tick} live {live} chunks {} {}",
                    sections.len(),
                    details.join(" ")
                )
                .unwrap();
            }
            fs::write(out.join("handover.txt"), rows).unwrap();
        } else {
            advance(&mut r, 6);
        }
        save(&r, out, &format!("{name}-impact"));
        advance(&mut r, 46);
        save(&r, out, name);
        inventory(&r, out, name);
        let u = &r.units[0];
        let current = cells(u, g, false);
        let work = if g > 0 { u.seg_dent(g - 1, local) } else { 0 };
        println!(
            "target loss {} dent {work} occupied {} probes {:?}",
            before.len() - current.len(),
            current.contains(&local),
            probes(u, 1)
        );
        assert!(
            !current.contains(&local) || work > 0,
            "untouched target in {name}"
        );
        if wreck {
            assert!(u.seg_gone.iter().all(|&lost| lost));
            assert!(current.is_empty());
            advance(&mut r, 140);
            let remains = if name == "wreck" {
                "remains"
            } else {
                "moving-remains"
            };
            save(&r, out, remains);
            inventory(&r, out, remains);
            continue;
        }
        if name == "edge" {
            let dents = u.segment_dents().clone();
            let pose = frame(u, g);
            pilot(&mut r, 1);
            save(&r, out, "drive");
            advance_damaged(&mut r, out, g, local);
            save(&r, out, "moved");
            let u = &r.units[0];
            let after = cells(u, g, false);
            assert_eq!(after, current);
            assert_eq!(&dents, u.segment_dents());
            assert_ne!(pose, frame(u, g));
            println!(
                "moved {} same cells {} same dents {}",
                pose != frame(u, g),
                current == after,
                dents == *u.segment_dents()
            );
            carry_damage(&r, out, g);
        }
    }
}
