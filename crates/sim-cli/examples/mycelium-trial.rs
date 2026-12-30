//! Native, input-free colony trial. The client can open the same snapshot
//! with --load <out>/t0000.bin --weapon shell. No scripted growth or hits.
#[path = "../src/fixture.rs"]
mod fixture;
#[path = "mycelium/graph.rs"]
mod graph;

use modding::range::{RangeEditor, RangeLayout};
use sim_core::blast::{battle::Phase, colony::AttackKind, BlastRange, FLOOR};
use std::{
    env, fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

fn serial(r: &mut BlastRange) {
    assert!(r.set_physics_workers(1) && r.set_navigation_workers(1));
}

fn save(dir: &Path, r: &BlastRange) -> BlastRange {
    let bytes = r.snapshot();
    let mut again = BlastRange::restore(r.config, &bytes)
        .unwrap_or_else(|| panic!("rejected own save at tick {}", r.tick));
    serial(&mut again);
    let hash = r.state_hash();
    assert_eq!(again.state_hash(), hash, "round trip at tick {}", r.tick);
    fs::write(dir.join(format!("t{:04}.bin", r.tick)), bytes).expect("write checkpoint");
    println!("COLONY_PROOF tick={} hash={hash:016x}", r.tick);
    again
}

#[derive(Clone, Copy, Debug)]
struct Observation {
    tick: u32,
    phase: Phase,
    allies: u32,
    enemies: u32,
    rounds: usize,
    waves: usize,
    mined: u64,
    delivered: u64,
    cargo: u64,
    lost: u64,
}

#[derive(Default)]
struct PhaseTrace {
    previous: Option<Observation>,
    terminal: Option<Observation>,
}

impl PhaseTrace {
    fn observe(&mut self, out: &mut impl Write, now: Observation, last: bool) {
        if let Some(end) = self.terminal {
            assert_eq!(now.phase, end.phase, "terminal phase at {}", now.tick);
            assert_eq!(
                (now.mined, now.delivered),
                (end.mined, end.delivered),
                "colony operated after combat at {}",
                now.tick
            );
        }
        if matches!(now.phase, Phase::Victory | Phase::Defeat | Phase::Draw) {
            self.terminal.get_or_insert(now);
        }
        let changed = self.previous.is_none_or(|old| {
            old.phase != now.phase
                || (old.allies == 0) != (now.allies == 0)
                || (old.enemies == 0) != (now.enemies == 0)
                || ((now.allies == 0 || now.enemies == 0)
                    && ((old.rounds == 0) != (now.rounds == 0)
                        || (old.waves == 0) != (now.waves == 0)))
        });
        self.previous = Some(now);
        if changed || last {
            let Observation {
                tick,
                phase,
                allies,
                enemies,
                rounds,
                waves,
                mined,
                delivered,
                cargo,
                lost,
            } = now;
            let growth = match phase {
                Phase::Fighting => "active",
                Phase::Setup => "waiting_for_battle",
                _ => "stopped_terminal_phase",
            };
            writeln!(
                out,
                "COLONY_PHASE tick={tick} phase={phase:?} growth={growth} allies={allies} enemies={enemies} rounds={rounds} waves={waves} mined={mined} delivered={delivered} cargo={cargo} lost={lost}"
            ).unwrap();
        }
    }
}

fn main() {
    let mut args = env::args().skip(1);
    let out = PathBuf::from(args.next().expect("new output directory"));
    let ticks: u32 = args.next().map_or(480, |s| s.parse().expect("ticks"));
    assert!((1..=2000).contains(&ticks));
    let which = args.next().unwrap_or_else(|| "contact".into());
    assert!(matches!(which.as_str(), "contact" | "probe" | "inspect" | "skirmish"));
    let probe = which == "probe";
    let skirmish = which == "skirmish";
    let candidate = args.next();
    assert!(candidate.is_none() || skirmish, "custom scenes are for combat trials only");
    assert!(args.next().is_none());
    let file = if skirmish {
        candidate.as_deref().unwrap_or("data/range-mycelium-skirmish.ron")
    } else if probe {
        "data/range-mycelium-probe.ron"
    } else {
        "data/range-mycelium.ron"
    };
    let src = fs::read_to_string(file).expect("from repository root");
    let layout = RangeLayout::from_ron(&src).expect("layout");
    let editor = RangeEditor::from_ron(include_str!("../../../data/range-editor.ron")).unwrap();
    let level = layout.ground_level.max(FLOOR + editor.subsoil_units);
    let map = layout
        .with_ground_level(level)
        .expect("client ground level");
    let gate = sim_core::blast::placement::Validator::default();
    gate.validate(&map).expect("spawn and support");
    let seed = map.colony.expect("colony seed");
    let mut r = BlastRange::with_layout(fixture::config(), map).unwrap();
    serial(&mut r);
    r.start_battle().unwrap();
    fs::create_dir(&out).expect("a fresh output directory");
    let mut graph = graph::Graph::new(&out, seed);
    let mut replay = save(&out, &r);
    let log = |name: &str| BufWriter::new(fs::File::create_new(out.join(name)).unwrap());
    fs::write(out.join("source.ron"), src).unwrap();
    let initial_team: Vec<_> = (0..r.units.len()).map(|id| r.allied(id)).collect();
    let mut phases = skirmish.then(|| log("phases.txt"));
    let mut proof = log("proof.csv");
    writeln!(proof, "tick,hash,roundtrip,continuation").unwrap();
    let mut trace = PhaseTrace::default();
    let mut fire = log("fire.csv");
    let mut hits = log("hits.csv");
    writeln!(fire, "tick,allied_shots,enemy_shots,impacts,active_rounds,live_friends,live_enemies").unwrap();
    writeln!(hits, "tick,x,y,z").unwrap();
    let mut engagements = 0;
    let mut timeline = log("ticks.csv");
    let mut nodes = log("nodes.csv");
    let mut contacts = log("contacts.csv");
    // Contacts may expire on the very tick the vehicle dies.
    let mut states = log("states.csv");
    writeln!(states, "tick,unit,alive,allied,core_cells,core_capacity,removed").unwrap();
    let mut previous = Vec::new();
    let mut drops = log("cargo.csv");
    writeln!(timeline,"tick,nodes,live,connected,sources,mined,carried,delivered,lost,stock,contacts,damage,changes").unwrap();
    writeln!(nodes, "tick,id,x,y,z,live,connected,parent,strength").unwrap();
    writeln!(
        contacts,
        "tick,unit,kind,x,y,z,surface,bore,progress,captured,allied,alive,damage"
    )
    .unwrap();
    writeln!(drops, "tick,x,y,z,material,mass").unwrap();
    let mut last = Vec::new();
    let mut seen = [None; 3];
    let mut bites = [0; 3];
    let mut caught = None;
    let mut first_delivery = None;
    let mut first_mined = None;
    let mut final_hash = 0;
    let base = r.matter.economy.stock(0);
    println!(
        "rate={} ground={level} ticks={ticks} scene={file}",
        sim_core::TICKS_PER_SECOND
    );
    for t in 0..=ticks {
        if t > 0 {
            r.step();
            replay.step();
        }
        assert_eq!(r.tick, t);
        if skirmish {
            assert_eq!(r.battle.phase, replay.battle.phase, "resumed phase at {t}");
        }
        assert!(fixture::balanced(&r) && fixture::balanced(&replay));
        let v = r.colony_view().expect("colony missing");
        assert_eq!(v.tick, t);
        graph.publish(v);
        if t % 40 == 0 || t == ticks {
            final_hash = r.state_hash();
            assert_eq!(
                replay.state_hash(),
                final_hash,
                "resumed divergence at tick {t}"
            );
            if t > 0 {
                replay = save(&out, &r);
            }
            // Same schema as the basin studies. Compare the *previous*
            // resumed interval before replacing it with a fresh snapshot.
            writeln!(proof, "{t},{final_hash:016x},1,{}", u8::from(t > 0)).unwrap();
        }
        let mut active = 0;
        let mut connected = 0;
        for (id, n) in v.nodes.iter().enumerate() {
            active += usize::from(n.live);
            connected += usize::from(n.connected);
            let parent = n.parent.map_or(-1, i64::from);
            let key = (n.at, n.live, n.connected, parent, n.strength / 128);
            if last.get(id) != Some(&key) {
                if id == last.len() {
                    last.push(key);
                } else {
                    last[id] = key;
                }
                let [x, y, z] = n.at;
                writeln!(
                    nodes,
                    "{t},{id},{x},{y},{z},{},{},{parent},{}",
                    n.live as u8, n.connected as u8, n.strength
                )
                .unwrap();
            }
        }
        let mut total = 0;
        for &([x, y, z], m, q) in &v.cargo {
            writeln!(drops, "{t},{x},{y},{z},{m},{q}").unwrap();
            total += q;
        }
        let mut removed = 0;
        let mut switched = 0;
        let mut count = [0u32; 2];
        let mut shots = [0u64; 2];
        for (id, actor) in r.battle.actors.iter().enumerate() {
            // Report cumulative counters against the starting roster, even after capture.
            let side = initial_team.get(id).copied().unwrap_or_else(|| r.allied(id));
            shots[side as usize] += u64::from(actor.fired);
        }
        for (id, u) in r.units.iter().enumerate() {
            count[r.allied(id) as usize] += u32::from(u.status.alive);
            let damage = u.removed.len() + u.seg_removed.len();
            removed += damage;
            // Count occupied cells in the chassis core envelope. Only the
            // engine's alive flag determines death, even with material left.
            let b = &u.body;
            let (x, y, z) = b.core;
            let side = b.core_size;
            let mut cells = 0usize;
            for i in x..x.saturating_add(side).min(b.vol.nx) {
                for j in y..y.saturating_add(side).min(b.vol.ny) {
                    for k in z..z.saturating_add(side).min(b.vol.nz) {
                        cells += usize::from(b.vol.get(i.into(), j.into(), k.into()));
                    }
                }
            }
            let capacity = usize::from(side).pow(3);
            let alive = u.status.alive as u8;
            let allied = r.allied(id) as u8;
            let state = (alive, allied, cells, capacity, damage);
            if previous.get(id) != Some(&state) || t == ticks {
                writeln!(states, "{t},{id},{alive},{allied},{cells},{capacity},{damage}").unwrap();
                if id == previous.len() {
                    previous.push(state);
                } else {
                    previous[id] = state;
                }
            }
            if initial_team.get(id).is_some_and(|&side| r.allied(id) != side) {
                switched += 1;
                if !skirmish {
                    assert!(u.status.alive);
                }
            }
        }
        for impact in &r.battle.impacts {
            let [x, y, z] = impact.at;
            writeln!(hits, "{t},{x},{y},{z}").unwrap();
            engagements += 1;
        }
        writeln!(fire, "{t},{},{},{},{},{},{}", shots[1], shots[0],
            r.battle.impacts.len(), r.battle.rounds.len(), count[1], count[0]).unwrap();
        let stock = r.matter.economy.stock(0);
        let lost = v
            .mined
            .checked_sub(total + v.delivered)
            .expect("minted ore");
        assert_eq!(stock, base + v.delivered, "bank at {t}");
        if let Some(out) = phases.as_mut() {
            trace.observe(
                out,
                Observation {
                    tick: t,
                    phase: r.battle.phase,
                    allies: count[1],
                    enemies: count[0],
                    rounds: r.battle.rounds.len(),
                    waves: r.battle.wave_progress().len(),
                    mined: v.mined,
                    delivered: v.delivered,
                    cargo: total,
                    lost,
                },
                t == ticks,
            );
        }
        if v.mined > 0 {
            first_mined.get_or_insert(t);
        }
        if v.delivered > 0 {
            first_delivery.get_or_insert(t);
        }
        writeln!(
            timeline,
            "{t},{},{active},{connected},{},{},{total},{},{lost},{stock},{},{removed},{switched}",
            v.nodes.len(),
            v.sources.len(),
            v.mined,
            v.delivered,
            v.attacks.len()
        )
        .unwrap();
        for a in &v.attacks {
            let [x, y, z] = a.anchor;
            let u = &r.units[a.unit];
            let damage = u.removed.len() + u.seg_removed.len();
            let i = match a.kind {
                AttackKind::Bind => 0,
                AttackKind::Bore => 1,
                AttackKind::Seize => 2,
            };
            seen[i].get_or_insert((t, a.unit));
            bites[i] = bites[i].max(damage);
            if a.captured {
                assert!(r.allied(a.unit));
                caught.get_or_insert((t, a.unit));
            }
            writeln!(
                contacts,
                "{t},{},{:?},{x},{y},{z},{},{},{},{},{},{},{damage}",
                a.unit,
                a.kind,
                a.surface.len(),
                a.bore.len(),
                a.progress,
                a.captured as u8,
                r.allied(a.unit) as u8,
                u.status.alive as u8
            )
            .unwrap();
        }
    }
    if let Some(mut phases) = phases {
        phases.flush().unwrap();
    }
    proof.flush().unwrap();
    graph.finish();
    for f in [&mut timeline, &mut nodes, &mut contacts, &mut drops, &mut states] {
        f.flush().unwrap();
    }
    let v = r.colony_view().unwrap();
    let report=format!("ticks={ticks} nodes={} mined={} delivered={} first={first_mined:?}/{first_delivery:?} contacts={seen:?} damage={bites:?} captured={caught:?} hash={final_hash:016x}",v.nodes.len(),v.mined,v.delivered);
    println!("{report}");
    fire.flush().unwrap();
    hits.flush().unwrap();
    if skirmish {
        println!("COLONY_COMBAT impacts={engagements}");
        assert!(engagements > 0, "no recorded impacts");
    } else if probe {
        assert!(seed.surveyed && v.nodes.iter().all(|n| !n.scout));
        assert_eq!(v.nodes.len(), 112);
        assert!(v.nodes.iter().all(|n| n.at[1] == level && n.at[2] == 60));
        assert_eq!(v.mined, r.matter.economy.per_voxel(17));
        assert!(v.cargo.is_empty() && v.mined == v.delivered && v.attacks.is_empty());
    } else if which == "contact" {
        assert!(
            first_mined.is_some() && first_delivery > first_mined,
            "no ore transport"
        );
        assert!(seen.iter().all(Option::is_some), "missing physical contact");
        assert!(bites[0] > 0 && bites[1] > 0, "no damage");
        assert!(caught.is_some(), "no change of control");
    }
    fs::write(out.join("verified.txt"), report + "\n").unwrap();
}

#[cfg(test)]
mod phase_tests {
    use super::*;

    const LAST_ENEMY: Observation = Observation {
        tick: 10,
        phase: Phase::Fighting,
        allies: 1,
        enemies: 0,
        rounds: 1,
        waves: 0,
        mined: 840,
        delivered: 420,
        cargo: 420,
        lost: 0,
    };

    #[test]
    fn distinguishes_empty_roster_from_terminal_phase_and_residual_loss() {
        let mut trace = PhaseTrace::default();
        let mut out = Vec::new();
        trace.observe(&mut out, LAST_ENEMY, false);
        let wave = Observation {
            tick: 11,
            rounds: 0,
            waves: 1,
            ..LAST_ENEMY
        };
        trace.observe(&mut out, wave, false);
        let end = Observation {
            tick: 12,
            waves: 0,
            phase: Phase::Victory,
            ..wave
        };
        trace.observe(&mut out, end, false);
        trace.observe(
            &mut out,
            Observation {
                tick: 13,
                cargo: 0,
                lost: 420,
                ..end
            },
            true,
        );
        let log = String::from_utf8(out).unwrap();
        assert_eq!(log.lines().count(), 4);
        assert!(log.contains("tick=11 phase=Fighting growth=active"));
        assert!(log.contains("tick=12 phase=Victory growth=stopped_terminal_phase"));
        assert!(log.ends_with("cargo=0 lost=420\n"));
    }

    #[test]
    #[should_panic(expected = "colony operated after combat")]
    fn catches_post_terminal_credit() {
        let mut trace = PhaseTrace::default();
        let end = Observation {
            phase: Phase::Defeat,
            ..LAST_ENEMY
        };
        trace.observe(&mut std::io::sink(), end, false);
        trace.observe(
            &mut std::io::sink(),
            Observation {
                tick: 11,
                delivered: 840,
                cargo: 0,
                ..end
            },
            true,
        );
    }
}
