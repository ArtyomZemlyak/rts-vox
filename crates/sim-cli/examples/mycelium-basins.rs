//! GPU-free observation of a real authored map and its public colony projection.
//! mycelium-basins <new-dir> [ticks] [all|full|N] [scene.ron]
//! The optional N is a prefix of mineral blocks, not a limit on discovered ore.
#[path = "../src/fixture.rs"]
mod fixture;
#[path = "mycelium/graph.rs"]
mod graph;

use modding::range::{RangeBlock, RangeEditor, RangeLayout};
use sim_core::blast::{BlastRange, FLOOR};
use std::{env, fs, io::{BufWriter, Write}, path::Path, time::Instant};

type Cell = [i32; 3];

fn mineral(mat: u16) -> bool {
    matches!(mat, 17..=19)
}

fn serial(r: &mut BlastRange) {
    assert!(r.set_physics_workers(1) && r.set_navigation_workers(1));
}

fn log(dir: &Path, name: &str, header: &str) -> BufWriter<fs::File> {
    let mut file = BufWriter::new(fs::File::create_new(dir.join(name)).unwrap());
    writeln!(file, "{header}").unwrap();
    file
}

// Sample actual initial solid-column ceilings. At most 129 x 129 points,
// including the outermost row and column. The short final interval is explicit.
fn terrain(dir: &Path, r: &BlastRange, level: i32) {
    let [w,_,d] = r.size();
    let step = (w.max(d)-1).div_ceil(128).max(1) as usize;
    let mut grid = log(dir,"terrain.csv","x,y,z");
    for z in (0..d-1).step_by(step).chain([d-1]) {
        for x in (0..w-1).step_by(step).chain([w-1]) {
            let y = r.world.column_ceiling(x,z);
            writeln!(grid,"{x},{y},{z}").unwrap();
        }
    }
    grid.flush().unwrap();
    let mut info = log(dir,"map.csv","width_dm,depth_dm,ground_dm,ticks_per_second");
    writeln!(info,"{w},{d},{level},{}",sim_core::TICKS_PER_SECOND).unwrap();
    info.flush().unwrap();
}

fn checkpoint(dir: &Path, r: &BlastRange, hash: u64, advance: bool) -> Option<u64> {
    let bytes = r.snapshot();
    let mut copy = BlastRange::restore(r.config, &bytes).expect("restore native checkpoint");
    serial(&mut copy);
    assert_eq!(copy.state_hash(), hash, "checkpoint {}", r.tick);
    fs::write(dir.join(format!("t{:04}.bin", r.tick)), bytes).unwrap();
    advance.then(|| {
        copy.step();
        assert!(fixture::balanced(&copy));
        copy.state_hash()
    })
}

fn contains(block: &RangeBlock, p: Cell) -> bool {
    (0..3).all(|axis| (block.min[axis]..block.max[axis]).contains(&p[axis]))
}

struct Basin {
    block: RangeBlock,
    first: Option<u32>,
    cells: u64,
    mass: u64,
    initial: Option<u64>,
}

// Count real cells, not declared volume. Avoid whole-world scans on arbitrary
// custom layouts. Overlapping volumes of the same ore cannot be split reliably.
// Export only measured ore columns. Empty, overlapped and uncounted
// blocks must not turn into fictitious reserves in the replay.
fn inventory(
    r: &BlastRange,
    block: &RangeBlock,
    mut out: Option<(usize, &mut BufWriter<fs::File>)>,
) -> u64 {
    let [a,b,c] = block.min;
    let [u,v,w] = block.max;
    let mut total = 0;
    for z in c..w {
        for x in a..u {
            let cells = (b..v).filter(|&y| {
                r.world.material(x as u32, y as u32, z as u32) == block.material
            }).count();
            total += cells as u64;
            if cells > 0 {
                if let Some((id, file)) = out.as_mut() {
                    writeln!(file, "{id},{x},{z},{cells}").expect("write vein columns");
                }
            }
        }
    }
    total
}

fn basins(r: &BlastRange, columns: &mut BufWriter<fs::File>) -> Vec<Basin> {
    let blocks = &r.layout.as_ref().unwrap().blocks;
    let mut budget = 1_000_000_u64;
    blocks.iter().enumerate().filter(|(_, b)| mineral(b.material)).enumerate().map(|(id,(i,b))| {
        let volume = (0..3).map(|k| (b.max[k]-b.min[k]) as u64).product::<u64>();
        let overlap = blocks.iter().enumerate().any(|(j,c)| {
            i != j && b.material == c.material
                && (0..3).all(|k| b.min[k] < c.max[k] && c.min[k] < b.max[k])
        });
        let initial = (volume <= budget && !overlap).then(|| {
            budget -= volume;
            inventory(r,b,Some((id,&mut *columns)))
        });
        Basin { block:b.clone(), first:None, cells:0, mass:0, initial }
    }).collect()
}

// Verify the credited transaction against the terrain edit and the actual
// packet in the published queue. Other miners can remove identical ore.
fn extraction(r: &BlastRange, amount: u64, out: &mut BufWriter<fs::File>) -> (Cell, u16) {
    let event = r.colony_pickup().expect("credited extraction without a packet");
    let [x, y, z] = event.source;
    let mat = event.material;
    assert_eq!((event.tick, event.amount), (r.tick, amount));
    assert!(mineral(mat) && r.matter.economy.per_voxel(mat) == amount);
    assert!(r.world.completed().iter().any(|&(e, old)| {
        e.mat == 0 && old == mat && !e.is_pulverize() && e.expected_material() == Some(old)
            && [e.x as i32, e.y as i32, e.z as i32] == event.source
    }), "missing accepted terrain edit for {event:?}");
    let view = r.colony_view().unwrap();
    let node = &view.nodes[event.carrier as usize];
    assert!(node.live);
    assert_eq!(view.cargo.len(), event.packet_index + 1);
    assert_eq!(view.cargo[event.packet_index], (node.at, mat, amount));
    writeln!(out, "{},{x},{y},{z},{mat},{amount},{},{}",
        event.tick, event.carrier, event.packet_index).unwrap();
    (event.source, mat)
}

fn run(dir: &Path, map: RangeLayout, ticks: u32, limit: usize) {
    let map = modding::range_colony::ore_prefix(map, limit).expect("colony ore selection");
    let raw = map.to_ron().expect("serialize selected layout");
    let editor = RangeEditor::from_ron(include_str!("../../../data/range-editor.ron")).unwrap();
    let level = map.ground_level.max(FLOOR + editor.subsoil_units);
    let map = map.with_ground_level(level).expect("client ground level");
    let seed = map.colony.expect("the map needs a colony");
    let check_bank = map.economy.is_none() && seed.allied;
    sim_core::blast::placement::Validator::default().validate(&map).expect("spawn and support");
    let mut r = BlastRange::with_layout(fixture::config(),map).unwrap();
    serial(&mut r);
    if r.battle_mode() { r.start_battle().expect("battle start"); }
    fs::create_dir(dir).expect("fresh recording folder");
    fs::write(dir.join("source.ron"), raw).unwrap();
    terrain(dir,&r,level);
    let mut graph = graph::Graph::new(dir,seed);
    let mut columns = log(dir, "columns.csv", "basin,x,z,cells");
    let mut areas = basins(&r, &mut columns);
    columns.flush().expect("write ore columns");
    let mut ticks_out = log(dir,"ticks.csv","tick,nodes,live,connected,sources,mined,carried,delivered,lost,stock,contacts,damage,changes");
    let mut nodes = log(dir,"nodes.csv","tick,id,x,y,z,live,connected,parent,strength");
    let mut cargo = log(dir,"cargo.csv","tick,x,y,z,material,mass");
    let mut contacts = log(dir,"contacts.csv","tick,unit,kind,x,y,z,surface,bore,progress,captured,allied,alive,damage");
    let mut births = log(dir,"growth.csv","tick,id,x,y,z,parent,r,g,b");
    let mut forks = log(dir,"forks.csv","tick,id,x,y,z,children,radial_dm");
    let mut harvest = log(dir,"harvest.csv","tick,basin,x,y,z,material,mass");
    let mut receipts = log(dir,"receipts.csv","tick,x,y,z,material,mass,carrier,packet");
    let mut stats = log(dir,"branches.csv","tick,fronts,connected_tips,forks,nonroot_forks,farthest_fork_dm,covered,unassigned_mass");
    let mut roles = log(dir,"activity.csv","tick,id,front,source,flow");
    let mut flags = Vec::new();
    let mut proof = log(dir,"proof.csv","tick,hash,roundtrip,continuation");
    let mut costs = log(dir,"cpu.csv","tick,step_us");
    let mut deposits = log(dir,"basins.csv","basin,x0,y0,z0,x1,y1,z1,material,initial_cells,first_tick,mined_cells,mined_mass,remaining_cells");
    let initial_team: Vec<_> = (0..r.units.len()).map(|id| r.allied(id)).collect();
    let stock = |s: &BlastRange| s.side_store(seed.allied)
        .map_or_else(|| s.matter.economy.stock(0), |(q,_)| q);
    let base = stock(&r);
    let mut previous: Vec<(Cell,bool,bool,i64,u16)> = Vec::new();
    let mut counts = Vec::new();
    let mut children = Vec::new();
    let mut expected = None;
    let (mut previous_mined, mut unknown, mut final_hash) = (0,0,0);
    let (mut peak, mut farthest) = (0,0);
    let mut first_delivery = None;
    for t in 0..=ticks {
        if t != 0 {
            let start=Instant::now();
            r.step();
            writeln!(costs,"{t},{}",start.elapsed().as_micros()).unwrap();
        }
        assert_eq!(r.tick,t);
        assert!(fixture::balanced(&r), "ledger at {t}");
        let checkpoint_tick = t == 0 || t == ticks/2 || t == ticks;
        if checkpoint_tick || expected.is_some() || t % 40 == 0 {
            final_hash = r.state_hash();
            let continuation = expected.is_some();
            if let Some(next) = expected.take() {
                assert_eq!(next,final_hash,"resumed game diverged at tick {t}");
            }
            if checkpoint_tick {
                expected = checkpoint(dir,&r,final_hash,t<ticks);
            }
            writeln!(proof,"{t},{final_hash:016x},{},{}",checkpoint_tick as u8,continuation as u8).unwrap();
        }
        let v = r.colony_view().expect("missing projection");
        assert_eq!(v.tick, t);
        graph.publish(v);
        children.clear();
        children.resize(v.nodes.len(),0usize);
        for n in v.nodes.iter().filter(|n| n.live && n.connected) {
            if let Some(id) = n.parent {
                let i = id as usize;
                assert!(v.nodes[i].live && v.nodes[i].connected && n.neighbours().contains(&id));
                children[i]+=1;
            }
        }
        let (mut live,mut connected,mut fronts,mut tips) = (0,0,0,0);
        let (mut split,mut off_root,mut far) = (0,0,0);
        counts.resize(v.nodes.len(),0usize);
        flags.resize(v.nodes.len(),(false,false,false));
        for (i,n) in v.nodes.iter().enumerate() {
            let [x,y,z]=n.at;
            live += usize::from(n.live);
            connected += usize::from(n.live && n.connected);
            fronts += usize::from(n.live && n.connected && n.front);
            tips += usize::from(n.live && n.connected && n.parent.is_some() && children[i] == 0);
            let parent = n.parent.map_or(-1,i64::from);
            let key = (n.at,n.live,n.connected,parent,n.strength/128);
            let born = n.live && previous.get(i).is_none_or(|&(at,alive,_,_,_)| at != n.at || !alive);
            if previous.get(i) != Some(&key) {
                if i == previous.len() { previous.push(key); } else { previous[i] = key; }
                writeln!(nodes,"{t},{i},{x},{y},{z},{},{},{parent},{}",n.live as u8,n.connected as u8,n.strength).unwrap();
            }
            if born {
                // Linear turquoise-to-amber time palette. Rendering data only.
                let u = 100*t/ticks;
                let (red,green,blue) = (65+190*u/100,225-50*u/100,204-135*u/100);
                writeln!(births,"{t},{i},{x},{y},{z},{parent},{red},{green},{blue}").unwrap();
            }
            let role = (n.front,n.source,n.flow);
            if role != flags[i] {
                flags[i] = role;
                writeln!(roles,"{t},{i},{},{},{}",n.front as u8,n.source as u8,n.flow as u8).unwrap();
            }
            let old = counts[i];
            let now = children[i];
            if old >= 2 || now >= 2 {
                let dx = i64::from(x-v.root[0]);
                let dz = i64::from(z-v.root[2]);
                let radial = (dx*dx+dz*dz).isqrt();
                if now >= 2 {
                    split += 1;
                    off_root += usize::from(i != 0);
                    far = far.max(radial);
                }
                if old != now || born {
                    writeln!(forks,"{t},{i},{x},{y},{z},{now},{radial}").unwrap();
                }
            }
            counts[i]=now;
        }
        peak = peak.max(off_root);
        farthest = farthest.max(far);
        let delta = v.mined.checked_sub(previous_mined).expect("mined decreased");
        previous_mined = v.mined;
        assert_eq!(r.colony_pickup().is_some(), delta > 0);
        if delta > 0 {
            let (p,mat) = extraction(&r,delta,&mut receipts);
            let [x,y,z]=p;
            let mut matches = areas.iter().enumerate()
                .filter(|(_,a)| a.block.material == mat && contains(&a.block,p))
                .map(|(i,_)| i);
            let which = matches.next().filter(|_| matches.next().is_none());
            if let Some(i) = which {
                let a=&mut areas[i];
                a.first.get_or_insert(t);
                a.cells+=1;
                a.mass+=delta;
            } else {
                unknown+=delta;
            }
            let area = which.map_or(-1,|i| i as i64);
            writeln!(harvest,"{t},{area},{x},{y},{z},{mat},{delta}").unwrap();
        }
        let covered = areas.iter().filter(|a| a.first.is_some()).count();
        let mut carried = 0_u64;
        for &([x,y,z],mat,q) in &v.cargo {
            carried+=q;
            writeln!(cargo,"{t},{x},{y},{z},{mat},{q}").unwrap();
        }
        let lost = v.mined.checked_sub(v.delivered+carried).expect("created cargo");
        let bank = stock(&r);
        if check_bank { assert_eq!(bank,base+v.delivered,"bank at {t}"); }
        if v.delivered>0 { first_delivery.get_or_insert(t); }
        let mut changed = 0;
        let mut removed = 0;
        for (i,u) in r.units.iter().enumerate() {
            changed += usize::from(initial_team.get(i).is_some_and(|&side| side!=r.allied(i)));
            removed += u.removed.len()+u.seg_removed.len();
        }
        for a in &v.attacks {
            let [x,y,z] = a.anchor;
            let u = &r.units[a.unit];
            let damage = u.removed.len()+u.seg_removed.len();
            writeln!(contacts,"{t},{},{:?},{x},{y},{z},{},{},{},{},{},{},{damage}",
                a.unit,a.kind,a.surface.len(),a.bore.len(),a.progress,a.captured as u8,
                r.allied(a.unit) as u8,u.status.alive as u8).unwrap();
        }
        writeln!(ticks_out,"{t},{},{live},{connected},{},{},{carried},{},{lost},{bank},{},{removed},{changed}",
            v.nodes.len(),v.sources.len(),v.mined,v.delivered,v.attacks.len()).unwrap();
        writeln!(stats,"{t},{fronts},{tips},{split},{off_root},{far},{covered},{unknown}").unwrap();
    }
    let v = r.colony_view().unwrap();
    assert_eq!(v.mined, unknown+areas.iter().map(|a| a.mass).sum::<u64>());
    for (i,a) in areas.iter().enumerate() {
        let [x,y,z]=a.block.min;
        let [u,b,w]=a.block.max;
        let first=a.first.map_or(-1,i64::from);
        let remaining=a.initial.map_or(-1,|_| inventory(&r,&a.block,None) as i64);
        let initial=a.initial.map_or(-1,|n| n as i64);
        writeln!(deposits,"{i},{x},{y},{z},{u},{b},{w},{},{initial},{first},{},{},{remaining}",
            a.block.material,a.cells,a.mass).unwrap();
    }
    graph.finish();
    for f in [&mut ticks_out,&mut nodes,&mut cargo,&mut contacts,&mut births,&mut forks,
        &mut harvest,&mut receipts,&mut stats,&mut proof,&mut costs,&mut deposits,&mut roles] {
        f.flush().expect("write recording");
    }
    let covered=areas.iter().filter(|a| a.first.is_some()).count();
    let firsts:Vec<_>=areas.iter().map(|a| a.first.map_or(-1,i64::from)).collect();
    let report=format!("ticks={ticks} nodes={} mined={} delivered={} first_delivery={first_delivery:?} covered={covered}/{} unknown_mass={unknown} peak_nonroot_forks={peak} farthest_fork_dm={farthest} receipts=v1 hash={final_hash:016x}",
        v.nodes.len(),v.mined,v.delivered,areas.len());
    println!("{} rate={} ground={level} firsts={firsts:?} {report}",dir.display(),sim_core::TICKS_PER_SECOND);
    fs::write(dir.join("verified.txt"),report+"\n").unwrap();
}

fn main() {
    let mut args=env::args().skip(1);
    let out=args.next().expect("new output directory");
    let ticks:u32=args.next().map_or(720,|s|s.parse().expect("ticks"));
    assert!((1..=20_000).contains(&ticks));
    let mode=args.next().unwrap_or_else(||"all".into());
    let file=args.next().unwrap_or_else(||"data/range-mycelium-branches.ron".into());
    assert!(args.next().is_none(),"expected folder [ticks] [all|full|N] [scene.ron]");
    let layout=RangeLayout::from_ron(&fs::read_to_string(&file).expect("scene path")).expect("layout");
    let total=layout.blocks.iter().filter(|b|mineral(b.material)).count();
    let mut limits=match mode.as_str() {
        "all" => vec![1,3,total],
        "full" => vec![total],
        _ => {
            let n:usize=mode.parse().expect("all, full or mineral block count");
            assert!(n<=total, "scene has only {total} authored mineral blocks");
            vec![n]
        }
    };
    limits.retain(|&n| n<=total);
    limits.sort_unstable();
    limits.dedup();
    fs::create_dir(&out).expect("new output directory with existing parent");
    for n in limits {
        run(&Path::new(&out).join(n.to_string()),layout.clone(),ticks,n);
    }
}
