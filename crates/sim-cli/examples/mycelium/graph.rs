//! Extra sparse replay channels shared by both observers. All positions,
//! connections, detections and transfers come from the public tick projection.
use modding::range_colony::Seed;
use sim_core::blast::colony::ColonyView;
use std::{
    collections::BTreeSet,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

type Writer = BufWriter<File>;
type Face = ([i32; 3], u16);
fn log(dir: &Path, name: &str, header: &str) -> Writer {
    let mut file = BufWriter::new(File::create_new(dir.join(name)).unwrap());
    writeln!(file, "{header}").unwrap();
    file
}

pub struct Graph {
    roles: Writer,
    bridges: Writer,
    faces: Writer,
    census: Writer,
    bits: Vec<u16>,
    links: Vec<Vec<u32>>,
    known: BTreeSet<Face>,
    step: u16,
}
impl Graph {
    pub fn new(dir: &Path, seed: Seed) -> Self {
        Self {
            roles: log(dir, "strands.csv", "tick,id,mask,band"),
            bridges: log(dir, "crosslinks.csv", "tick,a,b,present"),
            faces: log(dir, "sensed.csv", "tick,x,y,z,material,present"),
            census: log(
                dir,
                "canopy.csv",
                "tick,scouts,bridges,flow,reinforced,fronts",
            ),
            bits: Vec::new(),
            links: Vec::new(),
            known: BTreeSet::new(),
            step: seed.reinforcement,
        }
    }

    pub fn publish(&mut self, v: &ColonyView) {
        let t = v.tick;
        let mut totals = [0usize; 5];
        self.links.resize_with(v.nodes.len(), Vec::new);
        self.bits.resize(v.nodes.len(), u16::MAX);
        for (i, n) in v.nodes.iter().enumerate() {
            let flags = u16::from(n.front)
                | u16::from(n.source) << 1
                | u16::from(n.flow) << 2
                | u16::from(n.live && n.scout) << 3;
            // A binary magnitude band for actual accumulated traffic.
            // The first transported packet changes both scout status and width.
            let band = if n.live && !n.scout && i != 0 {
                u16::BITS - (n.strength / self.step).leading_zeros()
            } else {
                0
            };
            let bits = flags | (band as u16) << 4;
            if self.bits[i] != bits {
                writeln!(self.roles, "{t},{i},{flags},{band}").unwrap();
                self.bits[i] = bits;
            }
            assert!(!n.flow || (n.parent.is_some() && !n.scout && n.connected));
            totals[0] += usize::from(n.live && n.scout);
            totals[2] += usize::from(n.flow);
            totals[3] += usize::from(band >= 2);
            totals[4] += usize::from(n.front);
            // Non-parent links are reversible, canonical unordered pairs.
            // Revalidate physical adjacency even for isolated components.
            let old = &mut self.links[i];
            let mut next = [0u32; 24];
            let mut count = 0;
            for &id in n.neighbours() {
                if id as usize <= i {
                    continue;
                }
                let other = &v.nodes[id as usize];
                assert!(n.live && other.live && n.connected == other.connected);
                assert!(other.neighbours().contains(&(i as u32)));
                assert_eq!(
                    n.at[0]
                        .abs_diff(other.at[0])
                        .max(n.at[2].abs_diff(other.at[2])),
                    1
                );
                assert!(n.at[1].abs_diff(other.at[1]) <= 1);
                if n.parent == Some(id) || other.parent == Some(i as u32) {
                    continue;
                }
                next[count] = id;
                count += 1;
                if n.connected {
                    totals[1] += 1;
                }
            }
            let next = &next[..count];
            if old.as_slice() != next {
                for &id in old.iter().filter(|id| !next.contains(id)) {
                    writeln!(self.bridges, "{t},{i},{id},0").unwrap();
                }
                for &id in next.iter().filter(|id| !old.contains(id)) {
                    writeln!(self.bridges, "{t},{i},{id},1").unwrap();
                }
                old.clear();
                old.extend_from_slice(next);
            }
        }
        let known: BTreeSet<_> = v.sources.iter().copied().collect();
        for &([x, y, z], m) in self.known.difference(&known) {
            writeln!(self.faces, "{t},{x},{y},{z},{m},0").unwrap();
        }
        for &([x, y, z], m) in known.difference(&self.known) {
            writeln!(self.faces, "{t},{x},{y},{z},{m},1").unwrap();
        }
        self.known = known;
        let [scouts, bridges, flow, reinforced, fronts] = totals;
        writeln!(
            self.census,
            "{t},{scouts},{bridges},{flow},{reinforced},{fronts}"
        )
        .unwrap();
    }
    pub fn finish(mut self) {
        for file in [
            &mut self.roles,
            &mut self.bridges,
            &mut self.faces,
            &mut self.census,
        ] {
            file.flush().expect("write colony graph");
        }
    }
}
