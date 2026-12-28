//! Inspect actual combat on the authored rail front. The input is the
//! rail-frontline example save, with its original teams, guns and orders.
//! Write to a new directory so an earlier proof cannot be overwritten.
#[path = "../src/fixture.rs"]
mod fixture;

use sim_core::blast::BlastRange;
use std::{collections::BTreeSet, fs, path::Path};

/// Verify ownership separately from the snapshot bytes. A severed root
/// cell can belong to one chunk or the live stock, never to both.
fn report(r: &BlastRange, id: usize, initial: u32) {
    let u = &r.units[id];
    let mut parts = 0;
    let mut cells = BTreeSet::new();
    for p in &r.matter.debris.fragments {
        let Some(chunk) = p.chunk.as_deref() else {
            continue;
        };
        if usize::from(chunk.template) != id || chunk.segment.is_some() {
            continue;
        }
        parts += 1;
        for &cell in &chunk.cells {
            let [x, y, z] = cell.map(usize::from);
            assert!(
                !u.body.vol.get(x, y, z),
                "live cell and fragment share {cell:?}"
            );
            assert!(cells.insert(cell), "duplicate section owner at {cell:?}");
        }
    }
    let remaining = u.body.solid_count();
    assert!(remaining as usize + cells.len() <= initial as usize);
    println!(
        "STOCK tick={} id={} kind={:?} at={:?} live={} intact={} of={} chunks={} cells={}",
        r.tick,
        id,
        u.kind,
        u.at,
        u.status.alive,
        remaining,
        initial,
        parts,
        cells.len()
    );
}

fn main() {
    let mut args = std::env::args().skip(1);
    let input = args.next().expect("rail-frontline save path");
    let output = args.next().expect("new output folder");
    assert!(args.next().is_none(), "expected SAVE OUTPUT");
    let mut r = BlastRange::restore(fixture::config(), &fs::read(input).expect("read rail save"))
        .expect("rail-frontline save for this model catalogue");
    let output = Path::new(&output);
    fs::create_dir(output).expect("output directory must be new");
    r.set_physics_workers(1);
    r.set_navigation_workers(1);
    let roster: Vec<_> = r
        .units
        .iter()
        .enumerate()
        .filter(|(_, u)| u.kind.rail_car() && u.status.alive)
        .map(|(id, u)| (id, u.body.solid_count()))
        .collect();
    assert!(!roster.is_empty(), "expected live rolling stock");
    // Pair an uncut opening with the first contact and both continuations.
    println!(
        "RAIL_PROOF start tick={} hash={:016x}",
        r.tick,
        r.state_hash()
    );
    for &(id, count) in &roster {
        report(&r, id, count);
    }
    let mut hit = None;
    for _ in 0..320 {
        r.step();
        if let Some(&(id, count)) = roster.iter().find(|&&(id, n)| {
            let left = r.units[id].body.solid_count();
            n.saturating_sub(left) >= 40
        }) {
            hit = Some((id, count));
            break;
        }
    }
    let (id, count) = hit.expect("no substantial hit on a car in the opening 16 s");
    let save = |name: &str, r: &BlastRange| {
        let path = output.join(format!("{name}.bin"));
        let mut copy = fixture::save(path.to_str().expect("UTF-8 output"), r);
        copy.set_physics_workers(1);
        copy.set_navigation_workers(1);
        println!(
            "RAIL_PROOF {name} tick={} hash={:016x}",
            r.tick,
            r.state_hash()
        );
        report(r, id, count);
        report(&copy, id, count);
        copy
    };
    let mut copy = save("contact", &r);
    for t in 1..=80 {
        r.step();
        copy.step();
        if matches!(t, 1 | 4 | 12 | 30 | 80) {
            assert_eq!(r.state_hash(), copy.state_hash(), "divergence at +{t}");
            report(&r, id, count);
        }
        if t == 12 {
            save("breach", &r);
        }
    }
    save("aftermath", &r);
}
