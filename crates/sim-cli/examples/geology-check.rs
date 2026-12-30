//! Audit the two stock colony scenarios or variants of their RON data.
//! No world allocation. Physical columns, seats and placement come from the engine.
use modding::{
    range::{RangeEditor, RangeLayout, RangeUnitKind as Kind},
    range_colony::{ore_prefix, Seed},
    range_economy::RangeEconomy,
    range_frontier::{
        Contest,
        Faction::{Aliens, Cybers, Mycelium, Terrans},
    },
};
use sim_core::{
    blast::{placement::Validator, RangeTerrain, FLOOR},
    matter::resource_of,
};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
    env, fs,
    io::{self, Read},
    path::PathBuf,
};

type Cell = [i32; 3];
type Column<'a> = dyn Fn(i32, i32, i32, &mut [u16]) -> bool + 'a;
type Check<T> = Result<T, String>;

fn distance(a: Cell, b: Cell) -> i64 {
    (0..3).map(|i| i64::from(a[i] - b[i]).pow(2)).sum()
}

fn horizontal(a: Cell, b: Cell) -> i64 {
    distance([a[0], b[1], a[2]], b)
}

fn supported(read: &Column<'_>, [x, y, z]: Cell) -> bool {
    let mut pair = [0; 2];
    read(x, z, y - 1, &mut pair) && pair[0] != 0 && pair[1] == 0
}

// A witness uses only four-connected, level steps. Every visited point is
// supported, dry and in range. End beside a real exposed ore cell, not on it.
// Failure to find a witness in the budget is inconclusive for dynamic growth.
fn witness(seed: Seed, face: Cell, size: [u32; 3], read: &Column<'_>) -> Option<u32> {
    let goal = |p: Cell| (p[0] - face[0]).unsigned_abs() + (p[2] - face[2]).unsigned_abs();
    let inside = |p: Cell| {
        (0..3).all(|a| p[a] > 0 && p[a] + 1 < size[a] as i32)
            && distance(p, seed.root) <= i64::from(seed.reach).pow(2)
    };
    if !inside(face)
        || !inside(seed.root)
        || face[1] + 1 != seed.root[1]
        || !supported(read, seed.root)
    {
        return None;
    }
    let mut queue = BinaryHeap::from([Reverse((goal(seed.root), goal(seed.root), seed.root))]);
    let mut best = BTreeMap::from([(seed.root, 0)]);
    for _ in 0..24_000 {
        let Reverse((f, h, p)) = queue.pop()?;
        let steps = f - h;
        if best[&p] < steps {
            continue;
        }
        if h == 1 {
            return Some(steps);
        }
        if steps + 1 >= seed.max_nodes {
            continue;
        }
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let q = [p[0] + dx, p[1], p[2] + dz];
            if !inside(q) || best.get(&q).is_some_and(|&n| n <= steps + 1) || !supported(read, q) {
                continue;
            }
            best.insert(q, steps + 1);
            queue.push(Reverse((steps + 1 + goal(q), goal(q), q)));
        }
    }
    None
}

#[derive(Default)]
struct Vein {
    cells: u64,
    faces: Vec<Cell>,
    radial: u64,
    site_cells: Vec<u64>,
    host_faces: u64,
}

// Distinguish a buried crown from a surface face. Refuse competing geology
// or invalidated physical assumptions instead of crediting a box twice.
fn census(
    map: &RangeLayout,
    i: usize,
    seed: Seed,
    read: &Column<'_>,
    sites: &[Site],
) -> Check<Vein> {
    let b = &map.blocks[i];
    let [x0, y0, z0] = b.min;
    let [x1, y1, z1] = b.max;
    let mut v = Vein {
        site_cells: vec![0; sites.len()],
        ..Vein::default()
    };
    let mut col = vec![0; (y1 - y0 + 1) as usize];
    for z in z0..z1 {
        for x in x0..x1 {
            if !read(x, z, y0, &mut col) {
                return Err(format!("invalid column {x},{z}"));
            }
            // A fractured lens can own a cap of host rock above the ore.
            // Verify all of its cells, but never credit stone to inventory.
            let mut runs = map.block_runs(b, x, z);
            let span = runs.next();
            if let Some((lo, hi, material)) = runs.next() {
                if lo < y0 || hi > y1 || lo >= hi || material != 6
                    || span.is_none_or(|(_, top, _)| top != lo)
                    || !col[(lo-y0) as usize..(hi-y0) as usize].iter().all(|&m| m == material)
                {
                    return Err(format!("vein {} host mismatch at {x},{z}",i+1));
                }
                v.host_faces += u64::from(col[(hi-y0) as usize] == 0);
            }
            for k in 0..col.len() - 1 {
                let y = y0 + k as i32;
                let actual = col[k] == b.material;
                if actual != span.is_some_and(|(lo, hi, _)| y >= lo && y < hi) {
                    return Err(format!(
                        "vein {} generator/span mismatch at {x},{y},{z}",
                        i + 1
                    ));
                }
                if !actual {
                    continue;
                }
                v.cells += 1;
                let p = [x, y, z];
                for (n, site) in v.site_cells.iter_mut().zip(sites) {
                    *n += u64::from(site.in_sphere(p));
                }
                v.radial += u64::from(distance(p, seed.root) <= i64::from(seed.reach).pow(2));
                if col[k + 1] == 0 {
                    v.faces.push(p);
                }
            }
        }
    }
    v.faces
        .sort_unstable_by_key(|&p| (distance(seed.root, p), p));
    Ok(v)
}

#[derive(Clone, Copy)]
struct Site {
    name: &'static str,
    at: Cell,
    reach: i64,
}

impl Site {
    fn in_disc(self, p: Cell) -> bool {
        horizontal(self.at, p) <= self.reach.pow(2)
    }
    fn in_sphere(self, p: Cell) -> bool {
        distance(self.at, p) <= self.reach.pow(2)
    }
}

fn machine_sites(map: &RangeLayout, read: &Column<'_>) -> Check<Vec<Site>> {
    let eco = map.economy.as_ref().ok_or("missing economy")?;
    let pos = |kind| {
        map.units
            .iter()
            .position(|u| u.kind == kind)
            .ok_or_else(|| format!("missing {kind:?}"))
    };
    let reach = |kind| {
        eco.kind(kind)
            .map(|r| i64::from(r.dig_reach))
            .ok_or_else(|| format!("missing rules for {kind:?}"))
    };
    let (commander, storage, crawler, kil) = (
        pos(Kind::Commander)?,
        pos(Kind::GrebenStorage)?,
        pos(Kind::Crawler)?,
        pos(Kind::KilFactoryT1)?,
    );
    let gr = reach(Kind::Commander)?;
    let cr = reach(Kind::Crawler)?;
    let at = |id: usize| map.units[id].at;
    let [gx, y, gz] = at(storage);
    let south = [gx, y, gz + 400];
    let west = map.blocks.iter().map(|b| b.min[0]).min().ok_or("no ore")?;
    let east = map.blocks.iter().map(|b| b.max[0]).max().unwrap();
    let staging = [
        (west + east) / 2,
        y,
        (map.colony.unwrap().root[2] + at(crawler)[2]) / 2,
    ];
    // The two placements are independent counterfactuals. Neither assumes
    // that a mobile unit can path there or that a hub already exists.
    for (id, p) in [(storage, south), (commander, staging)] {
        let mut moved = map.clone();
        moved.units[id].at = p;
        Validator
            .validate(&moved)
            .map_err(|e| format!("alternate site {p:?}: {e}"))?;
    }
    let [kx, _, kz] = at(kil);
    for (name, x0, z0, x1, z1) in [
        ("south", gx - 176, south[2] - 80, gx + 176, south[2] + 80),
        ("Kil exit", kx - 520, kz - 64, kx - 160, kz + 64),
    ] {
        for z in z0..z1 {
            for x in x0..x1 {
                if !supported(read, [x, y, z]) {
                    return Err(format!("{name} not level at {x},{z}"));
                }
            }
        }
    }
    Ok(vec![
        Site {
            name: "Commander",
            at: at(commander),
            reach: gr,
        },
        Site {
            name: "Crawler",
            at: at(crawler),
            reach: cr,
        },
        Site {
            name: "Greben",
            at: at(storage),
            reach: gr,
        },
        Site {
            name: "South-pad",
            at: south,
            reach: gr,
        },
        Site {
            name: "Central-commander",
            at: staging,
            reach: gr,
        },
    ])
}

fn seats(map: &RangeLayout, living: bool) -> Check<RangeLayout> {
    if map.allow_overlap {
        return Err("placement checks disabled by allow_overlap".into());
    }
    if !living {
        // This is not a contest. Mirror both observers with the colony.
        let mut flip = map.clone();
        let seed = flip.colony.as_mut().ok_or("missing colony")?;
        seed.allied = !seed.allied;
        if !seed.allied && flip.economy.is_none() {
            flip.economy = Some(RangeEconomy::stock());
            println!("mirror-only second store supplied by stock economy");
        }
        flip.unit_yaws = (0..map.units.len()).map(|i| map.unit_yaw(i)).collect();
        for u in &mut flip.units {
            u.allied = !u.allied;
        }
        Validator
            .validate(&flip)
            .map_err(|e| format!("mirrored observers: {e}"))?;
        println!("observer seats=2, no machine mining in this scenario");
        return Ok(map.clone());
    }
    let mut first = None;
    for visitor in [Terrans, Cybers, Aliens] {
        for (player, rival) in [(Mycelium, visitor), (visitor, Mycelium)] {
            let rules = Contest {
                player,
                rival,
                ..Contest::stock()
            };
            let field = rules.colony_field(map.clone())?;
            let side = player == Mycelium;
            if field.colony.is_none_or(|s| s.allied != side)
                || field.units.len() != map.units.len()
                || field.units.iter().enumerate().any(|(i, u)| {
                    u.at != map.units[i].at
                        || u.kind != map.units[i].kind
                        || field.unit_yaw(i) != map.unit_yaw(i)
                        || (matches!(
                            u.kind,
                            Kind::Commander | Kind::GrebenStorage | Kind::Crawler
                        ) && u.allied == side)
                })
            {
                return Err(format!("seat mismatch {player:?}/{rival:?}"));
            }
            Validator
                .validate(&field)
                .map_err(|e| format!("{player:?}/{rival:?}: {e}"))?;
            println!("seat {player:?}/{rival:?} placement=ok colony_allied={side}");
            first.get_or_insert(field);
        }
    }
    first.ok_or("no valid seats".into())
}

// The holdfast in this recipe has zero yaw, an even centre, and a 200 mm
// pitch. Use occupied cells only. The empty margin of its box spans the seed.
fn root_gap(map: &RangeLayout, seed: Seed) -> Check<()> {
    let body = map.unit_body(0).ok_or("missing holdfast")?;
    let [nx, ny, nz] = body.size.map(i32::from);
    if map.unit_yaw(0) != 0 || body.cell_mm != Some(200) || body.voxels.is_none() {
        return Err("expected baked unrotated 200 mm holdfast".into());
    }
    let [x, y, z] = map.units[0].at;
    let mut min2 = i64::MAX;
    let mut gap = i32::MAX;
    for (index, code) in body.voxel_codes().enumerate() {
        if code.ok_or("bad voxel")? == 0 {
            continue;
        }
        let i = index as i32;
        let lo = [
            x - nx + 2 * (i % nx),
            y + 2 * (i / nx % ny),
            z - nz + 2 * (i / nx / ny),
        ];
        let delta: Cell = std::array::from_fn(|k| {
            (seed.root[k] - lo[k] - 2)
                .max(lo[k] - seed.root[k] - 1)
                .max(0)
        });
        min2 = min2.min(distance([0; 3], delta));
        if (lo[1]..lo[1] + 2).contains(&seed.root[1]) && (lo[2]..lo[2] + 2).contains(&seed.root[2])
        {
            gap = gap.min(seed.root[0] - lo[0] - 2);
        }
    }
    println!("base_x={x} occupied_cell_gap_squared_dm={min2} ground_row_gap_dm={gap}");
    if min2 == 0 || gap <= 0 || gap == i32::MAX {
        return Err("root overlaps or touches occupied shell, or lacks an eastern edge".into());
    }
    Ok(())
}

fn audit(map: &RangeLayout, living: bool, mats: &modding::Registry) -> Check<()> {
    let seed = map.colony.ok_or("missing colony")?;
    if map.strata.is_some()
        || !map.initial_debris.is_empty()
        || map
            .blocks
            .iter()
            .any(|b| !matches!(b.material, 17..=19) || b.max[1] != map.ground_level)
    {
        return Err("expected dry, isolated ore envelopes ending at ground level".into());
    }
    let mut budget = 0_u64;
    for (i, b) in map.blocks.iter().enumerate() {
        if map.blocks[..i]
            .iter()
            .any(|o| (0..3).all(|k| o.min[k] < b.max[k] && b.min[k] < o.max[k]))
        {
            return Err(format!("overlapping ore envelope {}", i + 1));
        }
        budget += (0..3)
            .map(|k| (b.max[k] - b.min[k]) as u64)
            .product::<u64>();
    }
    if budget > 4_000_000 {
        return Err("template exceeds audit budget".into());
    }
    let read = Validator.checked_columns(map).map_err(|e| e.to_string())?;
    if !supported(&read, seed.root) {
        return Err("no air over ground at colony root".into());
    }
    let [x, y, z] = seed.root;
    let mut bed = [0; 2];
    if !read(x, z, y - 1, &mut bed) {
        return Err("root outside layout".into());
    }
    println!("root={:?} below_and_air={bed:?}", seed.root);
    for (i, u) in map.units.iter().enumerate() {
        if !supported(&read, u.at) {
            return Err(format!("unsupported unit centre {i} at {:?}", u.at));
        }
    }
    let sites = if living {
        root_gap(map, seed)?;
        machine_sites(map, &read)?
    } else {
        vec![]
    };
    let mut by_material = BTreeMap::<u16, [u64; 4]>::new();
    let mut site_mass = vec![0_u64; sites.len()];
    let mut nearest: Vec<Option<(i64, Cell)>> = vec![None; sites.len()];
    let mut east_rich = false;
    let mut south_only = false;
    let mut all = 0;
    let mut host_faces = 0;
    let mut reachable = 0;
    let mut machine = 0;
    let mut failed = vec![];
    for (i, b) in map.blocks.iter().enumerate() {
        let v = census(map, i, seed, &read, &sites)?;
        let density = mats.get(b.material).ok_or("missing material")?.density;
        let mass = resource_of(v.cells, density);
        let row = by_material.entry(b.material).or_default();
        row[0] += v.cells;
        row[1] += v.faces.len() as u64;
        row[2] += mass;
        row[3] += resource_of(v.faces.len() as u64, density);
        let route = v
            .faces
            .iter()
            .take(8)
            .find_map(|&p| witness(seed, p, map.size, &read).map(|steps| (p, steps)));
        if route.is_some() {
            reachable += 1;
        }
        if route.is_none() || v.radial != v.cells {
            failed.push(i + 1);
        }
        let mut counts = vec![[0u32; 2]; sites.len()];
        for &p in &v.faces {
            for (j, &site) in sites.iter().enumerate() {
                counts[j][0] += u32::from(site.in_disc(p));
                counts[j][1] += u32::from(site.in_sphere(p));
                let candidate = (horizontal(site.at, p), p);
                if nearest[j].is_none_or(|old| candidate < old) {
                    nearest[j] = Some(candidate);
                }
            }
            if living {
                east_rich |= b.material == 18 && sites[1].in_sphere(p) && sites[2].in_sphere(p);
                south_only |= sites[3].in_sphere(p) && !sites[2].in_disc(p);
            }
        }
        for (mass, &cells) in site_mass.iter_mut().zip(&v.site_cells) {
            *mass += resource_of(cells, density);
        }
        if counts.iter().any(|c| c[1] > 0) {
            machine += 1;
        }
        all += mass;
        host_faces += v.host_faces;
        println!("vein={} mat={} cells={} IU={mass} exposed={} root_volume={} contact={route:?} disc_sphere={counts:?}",
            i+1,b.material,v.cells,v.faces.len(),v.radial);
    }
    if map.ore_lenses.is_some_and(|s| s.strike.is_some()) {
        println!("fracture_host_exposed={host_faces}");
    }
    println!("material [cells, exposed, IU, surface_IU]={by_material:?}");
    for (j, s) in sites.iter().enumerate() {
        println!(
            "site={} at={:?} reach={} nearest={:?} sphere_IU={}",
            s.name, s.at, s.reach, nearest[j], site_mass[j]
        );
    }
    let n = map.blocks.len();
    println!(
        "veins={n} root_paths={reachable} machine_site_union={machine} IU={all} trees={}",
        RangeTerrain::survey_trees(map.clone()).len()
    );
    if !failed.is_empty() {
        return Err(format!(
            "root radius or static contact witness failed for {failed:?}"
        ));
    }
    if living && (!east_rich || !south_only || machine != n) {
        return Err(format!(
            "machine coverage {machine}/{n} common_rich={east_rich} south_only={south_only}"
        ));
    }
    Ok(())
}

fn run() -> Check<()> {
    let mut args = env::args().skip(1);
    let living=match args.next().as_deref() {
        Some("--living")=>true, Some("--branches")=>false,
        _=>return Err("usage: geology-check (--living|--branches) FILE|- [--stock DIR] [--veins 1|3|10] [--base-x X]".into())
    };
    let input = args.next().ok_or("missing scene")?;
    let mut stock = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let mut n = if living { 32 } else { 10 };
    let mut base = None;
    while let Some(flag) = args.next() {
        let v = args.next().ok_or("missing flag value")?;
        match flag.as_str() {
            "--stock" => stock = PathBuf::from(v),
            "--veins" if !living && matches!(v.as_str(), "1" | "3" | "10") => {
                n = v.parse::<usize>().unwrap()
            }
            "--base-x" if living => base = Some(v.parse::<i32>().map_err(|_| "invalid X")?),
            _ => return Err(format!("unexpected {flag} {v}")),
        }
    }
    let mut text = String::new();
    if input == "-" {
        io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| e.to_string())?;
    } else {
        text = fs::read_to_string(&input).map_err(|e| format!("{input}: {e}"))?;
    }
    let data =
        |name: &str| fs::read_to_string(stock.join(name)).map_err(|e| format!("{name}: {e}"));
    let mut map = RangeLayout::from_ron(&text)?;
    let editor = RangeEditor::from_ron(&data("range-editor.ron")?)?;
    let level = map.ground_level.max(FLOOR + editor.subsoil_units);
    map = map.with_ground_level(level)?;
    if living {
        if map.units.len() != 14 || map.units[0].kind != Kind::Base {
            return Err("Living Veins roster changed".into());
        }
        if let Some(x) = base {
            map.units[0].at[0] = x;
        }
        if map.economy.is_none() {
            map.economy = Some(RangeEconomy::from_ron(&data("range-economy.ron")?)?);
        }
    } else if n < 10 {
        map = ore_prefix(map, n)?;
    }
    if map.blocks.len() != n {
        return Err(format!(
            "expected {n} ore blocks, found {}",
            map.blocks.len()
        ));
    }
    map.validate()?;
    let mats = modding::data::materials_from_ron(&data("range-materials.ron")?)
        .map_err(|e| e.to_string())?;
    let field = seats(&map, living)?;
    audit(&field, living, &mats)
}

fn main() {
    if let Err(e) = run() {
        eprintln!("geology-check: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn branches() -> RangeLayout {
        RangeLayout::from_ron(include_str!("../../../data/range-mycelium-branches.ron")).unwrap()
    }
    #[test]
    fn level_path_requires_support_and_a_side_contact() {
        let mut s = branches().colony.unwrap();
        s.root = [2, 5, 2];
        s.reach = 16;
        let floor = |_: i32, _: i32, _: i32, col: &mut [u16]| {
            col.copy_from_slice(&[6, 0]);
            true
        };
        let gap = |x: i32, z: i32, y: i32, col: &mut [u16]| x != 4 && floor(x, z, y, col);
        assert_eq!(witness(s, [8, 4, 2], [12, 12, 12], &floor), Some(5));
        assert_eq!(witness(s, [8, 4, 2], [12, 12, 12], &gap), None);
        s.reach = 6;
        assert_eq!(witness(s, [8, 4, 2], [12, 12, 12], &floor), None);
    }
    #[test]
    fn horizontal_command_and_automatic_cut_have_different_limits() {
        let site = Site {
            name: "test",
            at: [10, 4, 5],
            reach: 5,
        };
        assert!(site.in_disc([13, 3, 9]));
        assert!(!site.in_sphere([13, 3, 9]));
    }
    #[test]
    fn root_gap_uses_occupied_cells_not_body_bounds() {
        let mut m =
            RangeLayout::from_ron(include_str!("../../../data/range-living-veins.ron")).unwrap();
        let seed = m.colony.unwrap();
        for x in [852, 880, 881, 882] {
            m.units[0].at[0] = x;
            root_gap(&m, seed).unwrap();
        }
        m.units[0].at[0] = seed.root[0];
        assert!(root_gap(&m, seed).is_err());
    }
    #[test]
    fn physical_columns_agree_for_deep_lens_and_legacy_first_vein() {
        let mut m = ore_prefix(branches(), 1).unwrap();
        m.ore_lenses = None;
        // The legacy physical census used this deepened 41 × 25 bed.
        m.blocks[0].min = [721, m.ground_level - 13, 512];
        m.blocks[0].max = [762, m.ground_level, 537];
        let n = |map: &RangeLayout| {
            let read = Validator.checked_columns(map).unwrap();
            let mut check = [93; 2];
            assert!(!read(-1, 0, 0, &mut check));
            assert!(!read(1, 1, map.size[1] as i32 - 1, &mut check));
            assert_eq!(check, [93; 2]);
            census(map, 0, map.colony.unwrap(), &read, &[]).unwrap()
        };
        let original = n(&m);
        assert_eq!(original.cells, 41 * 25 * 13);
        assert_eq!(original.faces.len(), 41 * 25);
        m.ore_lenses = Some(modding::range::OreLenses::new(39101));
        let cut = n(&m);
        assert!(cut.cells > 0 && cut.cells < original.cells);
        assert!(!cut.faces.is_empty() && cut.faces.len() < original.faces.len());
        let mut joint = m.clone();
        joint.ore_lenses.as_mut().unwrap().strike = Some(modding::range::OreStrike::X);
        let fractured = n(&joint);
        assert!(fractured.host_faces > 0 && !fractured.faces.is_empty());
        let shifted = n(&joint.with_ground_level(112).unwrap());
        assert_eq!((fractured.cells, fractured.host_faces, fractured.faces.len()),
                   (shifted.cells, shifted.host_faces, shifted.faces.len()));
        let moved = n(&m.with_ground_level(112).unwrap());
        assert_eq!(
            (cut.cells, cut.faces.len()),
            (moved.cells, moved.faces.len())
        );
    }
}
