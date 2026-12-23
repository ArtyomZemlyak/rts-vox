//! Offline experiment on the exact live roots, camera targets and edit log.
//! The camera experiment isolates horizontal eligibility, before capacity
//! limits, slot ownership, async publication and occlusion. No GPU or window.
use super::*;
use std::collections::BTreeSet;

#[derive(serde::Deserialize)]
struct Rail {
    name: String,
    cameras: Vec<[f32; 8]>,
}

#[derive(serde::Deserialize)]
struct Film {
    count: usize,
    simulation: String,
    frames: Vec<Rail>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Box2 {
    lo: [i32; 2],
    hi: [i32; 2],
}

impl Box2 {
    fn around(w: TerrainWindow, padding: i32) -> Self {
        let lo = [w.origin[0], w.origin[2]].map(|x| x - padding);
        let hi = [0, 2].map(|i| w.origin[i] + w.dims[i] as i32 + padding);
        Self { lo, hi }
    }
    fn contains(self, point: [i32; 2]) -> bool {
        (0..2).all(|i| point[i] >= self.lo[i] && point[i] < self.hi[i])
    }
    fn pages(self, side: i32) -> impl Iterator<Item = [i32; 2]> {
        let span = |i: usize| self.lo[i].div_euclid(side)..=(self.hi[i] - 1).div_euclid(side);
        let z = span(1);
        span(0).flat_map(move |x| z.clone().map(move |z| [x, z]))
    }
}

fn window_of(sim: &BlastRange, [ex, ey, ez, tx, ty, tz, span, _]: [f32; 8]) -> TerrainWindow {
    let eye = Vec3::new(ex, ey, ez);
    let forward = (Vec3::new(tx, ty, tz) - eye).normalize();
    let ground = sim.ground_level();
    let point = if span == 0. {
        streaming::perspective_window_focus(eye, forward, ground as f32, sim.size())
    } else {
        eye + forward * ((ground as f32 - ey) / forward.y.min(-0.01))
    };
    TerrainWindow::around(
        sim.size(),
        [point.x as i32, ground, point.z as i32],
        TERRAIN_WINDOW,
        WINDOW_STEP,
    )
}

fn key(p: [i32; 2], side: i32) -> [i32; 2] {
    p.map(|x| x.div_euclid(side))
}

fn motion(roots: &[[i32; 2]], windows: &[TerrainWindow], side: i32, label: &str) {
    // At a cut start cold. For each change, visit only occupied tiles
    // touching either footprint. A tree can leave the old footprint, enter
    // the new one, or persist in the wider hold region of the new one.
    let mut groups = BTreeMap::<_, Vec<usize>>::new();
    for (i, &p) in roots.iter().enumerate() {
        groups.entry(key(p, side)).or_default().push(i);
    }
    let mut reference = vec![false; roots.len()];
    let mut indexed = reference.clone();
    let mut last = None;
    let (mut steps, mut visits, mut pages, mut switches, mut changed_pages) = (0, 0, 0, 0, 0);
    for &w in windows {
        let enter = Box2::around(w, 64);
        let keep = Box2::around(w, 128);
        if last == Some(keep) {
            continue;
        }
        let initial = last.is_none();
        let todo: BTreeSet<_> = keep
            .pages(side)
            .chain(last.unwrap_or(keep).pages(side))
            .collect();
        let mut changed = BTreeSet::new();
        for (i, &p) in roots.iter().enumerate() {
            reference[i] = enter.contains(p) || (reference[i] && keep.contains(p));
        }
        for coord in todo {
            let Some(indices) = groups.get(&coord) else {
                continue;
            };
            if !initial {
                visits += indices.len();
                pages += 1;
            }
            for &i in indices {
                let p = roots[i];
                let next = if indexed[i] { keep } else { enter };
                let active = next.contains(p);
                if !initial && active != indexed[i] {
                    switches += 1;
                    changed.insert(coord);
                }
                indexed[i] = active;
            }
        }
        assert_eq!(indexed, reference, "{label} at {steps:?} window changes");
        last = Some(keep);
        if !initial {
            steps += 1;
            changed_pages += changed.len();
        }
    }
    println!("WOODS_RAIL name={label} side={side} samples={} roots={} tiles={} steps={steps} all={} visits={visits} pages={pages} switches={switches} changed_pages={changed_pages}",windows.len(),roots.len(),groups.len(),roots.len()*steps);
}

fn damage(sim: &mut BlastRange, trees: &[Tree], sides: [i32; 3]) {
    const TICKS: usize = 520;
    assert!(sim.set_ai_vs_ai(true));
    sim.start_battle().unwrap();
    sim.set_physics_workers(2);
    sim.set_navigation_workers(2);
    let mut previous = vec![true; trees.len()];
    let mut counts = [0usize; 3];
    let (mut steps, mut edits, mut transitions) = (0, 0, 0);
    for _ in 0..TICKS {
        sim.step();
        let log = sim.world.edits();
        if !log.is_empty() {
            steps += 1;
        }
        edits += log.len();
        let dirty = sides.map(|s| {
            log.iter()
                .map(|e| key([e.x as i32, e.z as i32], s))
                .collect::<HashSet<_>>()
        });
        for (tree, was) in trees.iter().zip(&mut previous) {
            let [x, _, z] = tree.root;
            let alive = tree.standing(sim);
            for (i, s) in sides.iter().enumerate() {
                let visited = dirty[i].contains(&key([x, z], *s));
                counts[i] += usize::from(visited);
                assert!(
                    visited || *was == alive,
                    "tree changed outside the recorded tiles at tick {}",
                    sim.tick
                );
            }
            transitions += usize::from(*was != alive);
            *was = alive;
        }
    }
    let hash = sim.state_hash();
    println!("WOODS_DAMAGE ticks={TICKS} steps={steps} edits={edits} all={} visits={counts:?} transitions={transitions} state={hash:016x}",trees.len()*steps);
    assert_eq!(
        hash, 0xcd12fca0d8f010e6,
        "expected the reference 520 tick front-line battle"
    );
}

#[test]
fn negative_border_and_half_open_corners() {
    let area = Box2 {
        lo: [-1, -1],
        hi: [4, 4],
    };
    assert_eq!(
        area.pages(4).collect::<Vec<_>>(),
        [[-1, -1], [-1, 0], [0, -1], [0, 0]]
    );
    assert!(area.contains([-1, 3]));
    assert!(!area.contains([0, 4]));
}

#[test]
fn indexed_windows_match_full_sweep_at_cuts_and_reversals() {
    let windows = [80, 80, 40, 4000, 72, 48, 32, 8, 4000, 80].map(|x| TerrainWindow {
        origin: [x, 0, 40],
        dims: [120, 64, 120],
    });
    let roots: Vec<_> = (0..4400).map(|x| [x, 81]).collect();
    motion(&roots, &windows, 32, "fixture");
}

#[test]
#[ignore = "requires a locally captured PG v2 film and its front-line scenario"]
fn proving_ground_route_and_damage() {
    let home =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../out/proving-ground-v2");
    let film: Film =
        serde_json::from_slice(&std::fs::read(home.join("film/landscape.json")).unwrap()).unwrap();
    assert_eq!(film.simulation, "paused");
    assert_eq!(
        film.count,
        film.frames.iter().map(|r| r.cameras.len()).sum::<usize>()
    );
    let layout = read_layout(home.join("frontline.ron").to_str())
        .unwrap()
        .unwrap();
    let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
    let mut woods = Woods::default();
    woods.seed(&sim, &mut CanopyGrid::default());
    let trees: Vec<_> = woods
        .tiles
        .values()
        .flat_map(|t| t.trees.iter().copied())
        .collect();
    let roots: Vec<_> = trees.iter().map(|t| [t.root[0], t.root[2]]).collect();
    assert!(!roots.is_empty());
    let sides = [TILE / 2, TILE, TILE * 2];
    let mut all = Vec::new();
    for rail in &film.frames {
        let w: Vec<_> = rail.cameras.iter().map(|&c| window_of(&sim, c)).collect();
        assert!(!w.is_empty());
        println!("WOODS_START name={} origin={:?}", rail.name, w[0].origin);
        for s in sides {
            motion(&roots, &w, s, &rail.name);
        }
        all.extend(w);
    }
    all.extend_from_within(..);
    all[film.count..].reverse();
    motion(&roots, &all, TILE, "roundtrip");
    damage(&mut sim, &trees, sides);
}
