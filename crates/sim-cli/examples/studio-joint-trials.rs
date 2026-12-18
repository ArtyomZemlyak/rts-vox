//! CPU-only joint calibration trials across registered roster assemblies.
//! cargo run -p sim-cli --example studio-joint-trials --profile sim-test --
//!   [KINDS [CONTACT [POWERS [STEPS]]]] [--hits N] [--gap T] [--core]
//!   [--graze N] [--bias X,Y,Z] [--rep|--all-seams|--sweep LIST|--list]
//!   [--scene PATH] [--at X,Y,Z]
use fx::Fx;
use modding::{
    assembly,
    explosion::ExplosionConfig,
    range::{RangeLayout, RangeUnitKind as Kind},
};
use sim_core::{
    blast::{BlastRange, RangeUnit, SnapshotLimits},
    damage::{Frame, V3},
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::{self, Write},
    process,
};

const DEFAULT: &str = include_str!("../../../data/asset-studio/fleet/meridian/scene.ron");
const CHARGE: &str = include_str!("../../../data/explosion.ron");
const FX_SCALE: f64 = 4_294_967_296.0;
type Cell = [u8; 3];
type RetentionRule = (String, String, u16);
type RetentionMap = BTreeMap<usize, Vec<RetentionRule>>;

struct AssemblyMeta {
    retention: RetentionMap,
    max_dim: u16,
    seg_count: usize,
    has_contacts: Option<bool>,
}

struct SeenFrag {
    init_count: u32,
    last_count: u32,
    kick_v: f64,
    kick_vy: f64,
    chunk_ok: bool,
    target_hits: Vec<(TargetSpec, u32)>,
    total_hit: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum TargetSpec {
    Frame(usize),
    Member(usize, u8),
}

#[derive(Clone)]
struct Face {
    a: (usize, Cell),
    b: (usize, Cell),
    world: [i32; 3],
}

#[derive(Clone)]
struct Contact {
    name: String,
    ctype: &'static str,
    frame: usize,
    target_name: String,
    targets: Vec<TargetSpec>,
    target_init: u32,
    hold_min: u16,
    faces: Vec<Face>,
    core_spot: Option<[i32; 3]>,
    aliases: Vec<String>,
    parent_frame: Option<usize>,
}

struct FrameGraph {
    anchors: Vec<u8>,
    edges: Vec<(u8, u8)>,
}

struct Opts {
    kinds: Vec<Kind>,
    all_kinds: bool,
    selector: String,
    powers: Vec<u32>,
    steps: Option<usize>,
    hits: usize,
    gap: usize,
    graze: i32,
    bias: [i32; 3],
    with_core: bool,
    scene: Option<String>,
    at: Option<[i32; 3]>,
    settle: usize,
    list: bool,
}

fn usage() {
    eprintln!(
        "usage: studio-joint-trials [KINDS [CONTACT [POWERS [STEPS]]]] [FLAGS]\n\
         KINDS:   ALL, single kind, or comma list (default: Fumarole)\n\
         CONTACT: list, rep, all, core, a+b, limb base, comma subset, or a~b series\n\
         POWERS:  comma-separated charge powers (default: 2450,4900,9800)\n\
         STEPS:   simulation ticks per trial (default: 40, auto-extended for --hits)\n\
         FLAGS:   --hits N --gap T --graze N --bias X,Y,Z --core --rep --all-seams --list\n\
                  --sweep LIST --powers CSV --steps N --settle N --scene PATH --at X,Y,Z"
    );
}

fn arg_val<'a>(args: &'a [String], i: usize, flag: &str) -> Result<&'a str, String> {
    args.get(i)
        .map(String::as_str)
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_usize(args: &[String], i: usize, flag: &str) -> Result<usize, String> {
    let s = arg_val(args, i, flag)?;
    s.parse()
        .map_err(|_| format!("invalid integer '{s}' for {flag}"))
}

fn parse_i32(args: &[String], i: usize, flag: &str) -> Result<i32, String> {
    let s = arg_val(args, i, flag)?;
    s.parse()
        .map_err(|_| format!("invalid integer '{s}' for {flag}"))
}

fn parse_powers(s: &str) -> Result<Vec<u32>, String> {
    let out: Result<Vec<u32>, _> = s
        .split(',')
        .filter(|t| !t.trim().is_empty())
        .map(|t| {
            t.trim()
                .parse::<u32>()
                .map_err(|_| format!("invalid power '{t}'"))
        })
        .collect();
    let v = out?;
    if v.is_empty() {
        Err("powers list is empty".into())
    } else {
        Ok(v)
    }
}

fn parse_xyz(s: &str, flag: &str) -> Result<[i32; 3], String> {
    let nums: Result<Vec<i32>, _> = s
        .split(',')
        .map(|t| {
            t.trim()
                .parse::<i32>()
                .map_err(|_| format!("invalid coord '{t}'"))
        })
        .collect();
    nums?
        .try_into()
        .map_err(|_| format!("expected X,Y,Z for {flag}, got '{s}'"))
}

fn parse_kinds(s: &str) -> Result<Vec<Kind>, String> {
    if s.eq_ignore_ascii_case("ALL") {
        return Ok(Kind::ALL.into_iter().collect());
    }
    let mut out = Vec::new();
    for tok in s.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        let k = Kind::ALL
            .into_iter()
            .find(|k| format!("{k:?}").eq_ignore_ascii_case(tok))
            .ok_or_else(|| format!("unknown kind '{tok}'"))?;
        out.push(k);
    }
    if out.is_empty() {
        Err("kinds list is empty".into())
    } else {
        Ok(out)
    }
}

fn parse_opts() -> Result<Opts, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut opts = Opts {
        kinds: parse_kinds("Fumarole")?,
        all_kinds: false,
        selector: "rep".into(),
        powers: vec![2450, 4900, 9800],
        steps: None,
        hits: 1,
        gap: 12,
        graze: 0,
        bias: [0, 0, 0],
        with_core: false,
        scene: None,
        at: None,
        settle: 31,
        list: false,
    };
    let mut pos = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                usage();
                process::exit(0);
            }
            "--list" => opts.list = true,
            "--rep" => opts.selector = "rep".into(),
            "--all-seams" => opts.selector = "all".into(),
            "--core" => opts.with_core = true,
            "--hits" => {
                i += 1;
                opts.hits = parse_usize(&args, i, "--hits")?.max(1);
            }
            "--gap" => {
                i += 1;
                opts.gap = parse_usize(&args, i, "--gap")?;
            }
            "--graze" => {
                i += 1;
                opts.graze = parse_i32(&args, i, "--graze")?;
            }
            "--bias" => {
                i += 1;
                opts.bias = parse_xyz(arg_val(&args, i, "--bias")?, "--bias")?;
            }
            "--steps" => {
                i += 1;
                opts.steps = Some(parse_usize(&args, i, "--steps")?.max(1));
            }
            "--settle" => {
                i += 1;
                opts.settle = parse_usize(&args, i, "--settle")?;
            }
            "--powers" => {
                i += 1;
                opts.powers = parse_powers(arg_val(&args, i, "--powers")?)?;
            }
            "--sweep" => {
                i += 1;
                opts.selector = arg_val(&args, i, "--sweep")?.to_owned();
            }
            "--at" => {
                i += 1;
                opts.at = Some(parse_xyz(arg_val(&args, i, "--at")?, "--at")?);
            }
            "--scene" => {
                i += 1;
                let p = arg_val(&args, i, "--scene")?;
                opts.scene = Some(fs::read_to_string(p).map_err(|e| format!("read {p}: {e}"))?);
            }
            s if s.starts_with('-') => return Err(format!("unknown flag '{s}'")),
            s => pos.push(s.to_owned()),
        }
        i += 1;
    }
    if pos.len() > 4 {
        return Err("too many positional arguments".into());
    }
    if let Some(s) = pos.first() {
        opts.all_kinds = s.eq_ignore_ascii_case("ALL");
        opts.kinds = parse_kinds(s)?;
    }
    if let Some(s) = pos.get(1) {
        if s.eq_ignore_ascii_case("list") {
            opts.list = true;
        } else {
            opts.selector = s.clone();
        }
    }
    if let Some(s) = pos.get(2) {
        opts.powers = parse_powers(s)?;
    }
    if let Some(s) = pos.get(3) {
        opts.steps = Some(
            s.parse::<usize>()
                .map_err(|_| format!("invalid steps '{s}'"))?
                .max(1),
        );
    }
    Ok(opts)
}

fn load_assembly(kind: Kind) -> Option<AssemblyMeta> {
    #[cfg(feature = "foundry")]
    if let Some((tpl, plan, retention)) = sim_core::blast::foundry::export_joints(kind) {
        let mut map = RetentionMap::new();
        let aligned = plan.len() == retention.len()
            && plan.iter().zip(&retention).all(|((_, j), rules)| {
                rules.iter().all(|(p, c, _)| {
                    j.names().iter().any(|n| n == p) && j.names().iter().any(|n| n == c)
                })
            });
        if aligned {
            for ((frame, _), rules) in plan.iter().zip(retention) {
                map.insert(*frame, rules);
            }
        } else {
            for (frame, rules) in retention.into_iter().enumerate() {
                map.insert(frame, rules);
            }
        }
        let mut max_dim = u16::from(tpl.vol.nx.max(tpl.vol.ny).max(tpl.vol.nz));
        for seg in &tpl.segments {
            max_dim = max_dim.max(u16::from(
                seg.body.vol.nx.max(seg.body.vol.ny).max(seg.body.vol.nz),
            ));
        }
        let has_contacts = plan
            .iter()
            .any(|(_, j)| !j.pins().is_empty() || !j.mount().is_empty());
        return Some(AssemblyMeta {
            retention: map,
            max_dim,
            seg_count: tpl.segments.len(),
            has_contacts: Some(has_contacts),
        });
    }
    let stock = assembly::stock(kind)?;
    let mut map = RetentionMap::new();
    for g in &stock.grids {
        let rules = g
            .retention
            .iter()
            .map(|(p, c, m)| (p.as_str().to_owned(), c.as_str().to_owned(), *m))
            .collect();
        map.insert(usize::from(g.frame), rules);
    }
    Some(AssemblyMeta {
        retention: map,
        max_dim: 0,
        seg_count: 0,
        has_contacts: None,
    })
}

fn unit_has_joints(u: &RangeUnit) -> bool {
    u.body.joints.is_some() || u.body.segments.iter().any(|s| s.body.joints.is_some())
}

fn is_large_kind(kind: Kind, meta: Option<&AssemblyMeta>) -> bool {
    let name = format!("{kind:?}");
    name.eq_ignore_ascii_case("Walker04")
        || name.to_ascii_lowercase().starts_with("walker04")
        || meta.is_some_and(|m| m.max_dim >= 128 || m.seg_count >= 12)
}

fn spawn_range(
    kind: Kind,
    scene: Option<&str>,
    at: Option<[i32; 3]>,
    settle: usize,
    large: bool,
    require_joints: bool,
) -> Result<BlastRange, String> {
    let mut l =
        RangeLayout::from_ron(scene.unwrap_or(DEFAULT)).map_err(|e| format!("scene RON: {e:?}"))?;
    if l.units.is_empty() {
        return Err("scene has no unit slot".into());
    }
    if scene.is_none() {
        l.units.truncate(1);
        if large {
            l.size = [832, 768, 832];
        }
    }
    let pos = at.unwrap_or_else(|| {
        if scene.is_some() {
            l.units[0].at
        } else if large {
            [416, 80, 416]
        } else {
            [256, 80, 256]
        }
    });
    l.clear_unit_bodies();
    l.units[0].kind = kind;
    l.units[0].at = pos;
    l.target = pos;
    l.linked_parts = true;
    let cfg = ExplosionConfig::from_ron(CHARGE).map_err(|e| format!("explosion RON: {e:?}"))?;
    let mut r = BlastRange::with_layout(cfg, l).map_err(|e| format!("spawn {kind:?}: {e:?}"))?;
    for _ in 0..settle {
        r.step();
    }
    if !r.units[0].status.alive {
        return Err(format!("{kind:?} died during settle ({settle} ticks)"));
    }
    if require_joints && !unit_has_joints(&r.units[0]) {
        return Err(format!("{kind:?} has no linked joints"));
    }
    Ok(r)
}

fn build_field(
    kind: Kind,
    scene: Option<&str>,
    at: Option<[i32; 3]>,
    settle: usize,
    large_hint: bool,
    require_joints: bool,
) -> Result<(BlastRange, bool), String> {
    match spawn_range(kind, scene, at, settle, large_hint, require_joints) {
        Ok(r) => Ok((r, large_hint)),
        Err(e) if !large_hint && scene.is_none() && at.is_none() => {
            spawn_range(kind, scene, at, settle, true, require_joints)
                .map(|r| (r, true))
                .map_err(|_| e)
        }
        Err(e) => Err(e),
    }
}

fn clone_range(
    base: &BlastRange,
    snap: &mut Option<Vec<u8>>,
    kind: Kind,
    opts: &Opts,
    large: bool,
    require_joints: bool,
) -> Result<BlastRange, String> {
    if let Some(bytes) = snap.as_deref() {
        if let Ok(copy) =
            BlastRange::restore_with_limits(base.config, bytes, SnapshotLimits::DEFAULT)
        {
            return Ok(copy);
        }
        *snap = None;
    }
    spawn_range(
        kind,
        opts.scene.as_deref(),
        opts.at,
        opts.settle,
        large,
        require_joints,
    )
}

fn fx_f64(v: Fx) -> f64 {
    v.raw() as f64 / FX_SCALE
}
fn cell_world(f: Frame, p: Cell) -> V3 {
    f.world(p.map(|v| Fx::from_ratio(2 * i32::from(v) + 1, 2)))
}
fn trunc_v3(q: V3) -> [i32; 3] {
    [q.x, q.y, q.z].map(Fx::to_int_trunc)
}
fn pose_at(u: &RangeUnit, frame: usize, p: Cell) -> Frame {
    if frame == 0 {
        u.root_frame(usize::from(p[1]))
    } else {
        u.seg_frames[frame - 1]
    }
}
fn world_mid(u: &RangeUnit, a: (usize, Cell), b: (usize, Cell)) -> [i32; 3] {
    let wa = cell_world(pose_at(u, a.0, a.1), a.1);
    let wb = cell_world(pose_at(u, b.0, b.1), b.1);
    trunc_v3(wa.add(wb).scale(Fx::from_ratio(1, 2)))
}
fn cell_live(u: &RangeUnit, frame: usize, [x, y, z]: Cell) -> bool {
    if frame == 0 {
        u.body
            .vol
            .get(usize::from(x), usize::from(y), usize::from(z))
    } else {
        !u.seg_gone.get(frame - 1).copied().unwrap_or(false)
            && u.body.segments.get(frame - 1).is_some_and(|s| {
                s.body
                    .vol
                    .get(usize::from(x), usize::from(y), usize::from(z))
            })
    }
}
fn owner_at(u: &RangeUnit, frame: usize, p: Cell) -> u8 {
    let j = if frame == 0 {
        u.body.joints.as_deref()
    } else {
        u.body
            .segments
            .get(frame - 1)
            .and_then(|s| s.body.joints.as_deref())
    };
    j.map_or(0, |j| j.owner(p))
}
fn target_hit(u: &RangeUnit, targets: &[TargetSpec], frame: usize, p: Cell) -> bool {
    targets.iter().any(|&t| match t {
        TargetSpec::Frame(f) => f == frame,
        TargetSpec::Member(f, id) => f == frame && owner_at(u, frame, p) == id,
    })
}
fn anim_parent(u: &RangeUnit, seg_idx: usize) -> Option<usize> {
    let n_frames = 1 + u.body.segments.len();
    let pf = usize::from(u.body.segments.get(seg_idx)?.attach.parent);
    (pf < n_frames && pf != seg_idx + 1).then_some(pf)
}
fn support_parent(u: &RangeUnit, seg_idx: usize) -> Option<usize> {
    let n_frames = 1 + u.body.segments.len();
    let seg = u.body.segments.get(seg_idx)?;
    let pf = seg
        .body
        .joints
        .as_deref()
        .filter(|j| !j.mount().is_empty())
        .and_then(|j| j.mount_parent)
        .map_or(usize::from(seg.attach.parent), usize::from);
    (pf < n_frames && pf != seg_idx + 1).then_some(pf)
}

fn frame_solid(u: &RangeUnit, frame: usize) -> u32 {
    if frame == 0 {
        u.body.solid_count()
    } else if u.seg_gone.get(frame - 1).copied().unwrap_or(false) {
        0
    } else {
        u.body
            .segments
            .get(frame - 1)
            .map_or(0, |s| s.body.solid_count())
    }
}

fn unit_material(u: &RangeUnit) -> u64 {
    u64::from(u.body.solid_count())
        + u.body
            .segments
            .iter()
            .enumerate()
            .filter(|(i, _)| !u.seg_gone.get(*i).copied().unwrap_or(false))
            .map(|(_, s)| u64::from(s.body.solid_count()))
            .sum::<u64>()
}

fn material(r: &BlastRange) -> u64 {
    r.units.iter().map(unit_material).sum()
}

fn range_detached(r: &BlastRange) -> (u64, u64) {
    r.units.iter().fold((0u64, 0u64), |(rd, sd), u| {
        (rd + u.detached as u64, sd + u.seg_detached as u64)
    })
}

fn range_removed(r: &BlastRange) -> (u64, u64) {
    r.units.iter().fold((0u64, 0u64), |(rr, sr), u| {
        (rr + u.removed.len() as u64, sr + u.seg_removed.len() as u64)
    })
}

fn core_cell(u: &RangeUnit) -> Cell {
    let b = &u.body;
    let c = b.core;
    [
        c.0.saturating_add(b.core_size / 2)
            .min(b.vol.nx.saturating_sub(1)),
        c.1.saturating_add(b.core_size / 2)
            .min(b.vol.ny.saturating_sub(1)),
        c.2.saturating_add(b.core_size / 2)
            .min(b.vol.nz.saturating_sub(1)),
    ]
}

fn unit_center(u: &RangeUnit) -> [i32; 3] {
    let p = core_cell(u);
    trunc_v3(cell_world(u.root_frame(usize::from(p[1])), p))
}

fn shift_spot(center: [i32; 3], spot: [i32; 3], graze: i32, bias: [i32; 3]) -> [i32; 3] {
    let mut out = spot;
    if graze != 0 {
        let dx = f64::from(spot[0].saturating_sub(center[0]));
        let mut dy = f64::from(spot[1].saturating_sub(center[1]));
        let dz = f64::from(spot[2].saturating_sub(center[2]));
        if dy < 0.0 && (dx != 0.0 || dz != 0.0) {
            dy = 0.0;
        }
        let len = (dx * dx + dy * dy + dz * dz).sqrt();
        let (ux, uy, uz) = if len > 0.0 {
            (dx / len, dy / len, dz / len)
        } else {
            (1.0, 0.0, 0.0)
        };
        let g = f64::from(graze);
        out[0] = out[0].saturating_add((ux * g).round() as i32);
        out[1] = out[1].saturating_add((uy * g).round() as i32);
        out[2] = out[2].saturating_add((uz * g).round() as i32);
    }
    for k in 0..3 {
        out[k] = out[k].saturating_add(bias[k]);
    }
    out
}

fn normalize_targets(targets: &mut Vec<TargetSpec>) {
    targets.sort_unstable();
    targets.dedup();
    let frames: BTreeSet<usize> = targets
        .iter()
        .filter_map(|t| match *t {
            TargetSpec::Frame(f) => Some(f),
            TargetSpec::Member(_, _) => None,
        })
        .collect();
    targets.retain(|t| match *t {
        TargetSpec::Frame(_) => true,
        TargetSpec::Member(f, _) => !frames.contains(&f),
    });
}

fn target_init_from_counts(targets: &[TargetSpec], counts: &[Vec<u32>]) -> u32 {
    targets
        .iter()
        .map(|&t| match t {
            TargetSpec::Frame(f) => counts[f].iter().copied().sum::<u32>(),
            TargetSpec::Member(f, id) => counts[f][usize::from(id)],
        })
        .sum()
}

fn frame_target_live(u: &RangeUnit, targets: &[TargetSpec], frame: usize) -> u64 {
    let solid = frame_solid(u, frame);
    if solid == 0 {
        return 0;
    }
    if targets.contains(&TargetSpec::Frame(frame)) {
        return u64::from(solid);
    }
    let mut want = [false; 256];
    let mut any = false;
    for &t in targets {
        if let TargetSpec::Member(tf, id) = t {
            if tf == frame {
                want[usize::from(id)] = true;
                any = true;
            }
        }
    }
    if !any {
        return 0;
    }
    let b = if frame == 0 {
        &u.body
    } else {
        &u.body.segments[frame - 1].body
    };
    let Some(j) = b.joints.as_deref() else {
        return if want[0] { u64::from(solid) } else { 0 };
    };
    if !j.has_seams() {
        return if want[0] { u64::from(solid) } else { 0 };
    }
    let v = &b.vol;
    let mut n = 0u64;
    for z in 0..v.nz {
        for y in 0..v.ny {
            for x in 0..v.nx {
                if v.get(usize::from(x), usize::from(y), usize::from(z))
                    && want[usize::from(j.owner([x, y, z]))]
                {
                    n += 1;
                }
            }
        }
    }
    n
}

fn reachable_members(
    anchors: &[u8],
    edges: &[(u8, u8)],
    blocked: &BTreeSet<u8>,
) -> BTreeSet<u8> {
    let mut seen = BTreeSet::new();
    let mut stack = Vec::new();
    for &a in anchors {
        if !blocked.contains(&a) && seen.insert(a) {
            stack.push(a);
        }
    }
    while let Some(cur) = stack.pop() {
        for &(a, b) in edges {
            let next = if a == cur {
                b
            } else if b == cur {
                a
            } else {
                continue;
            };
            if !blocked.contains(&next) && seen.insert(next) {
                stack.push(next);
            }
        }
    }
    seen
}

fn member_distances(anchors: &[u8], edges: &[(u8, u8)], count: usize) -> Vec<u16> {
    let mut dist = vec![u16::MAX; count];
    let mut queue = VecDeque::new();
    for &a in anchors {
        let idx = usize::from(a);
        if idx < count && dist[idx] == u16::MAX {
            dist[idx] = 0;
            queue.push_back(a);
        }
    }
    while let Some(cur) = queue.pop_front() {
        let next_d = dist[usize::from(cur)].saturating_add(1);
        for &(a, b) in edges {
            let nb = if a == cur {
                b
            } else if b == cur {
                a
            } else {
                continue;
            };
            let idx = usize::from(nb);
            if idx < count && dist[idx] == u16::MAX {
                dist[idx] = next_d;
                queue.push_back(nb);
            }
        }
    }
    dist
}

fn expand_carried_targets(
    u: &RangeUnit,
    graphs: &[FrameGraph],
    mut targets: Vec<TargetSpec>,
) -> Vec<TargetSpec> {
    normalize_targets(&mut targets);
    let empty = BTreeSet::new();
    let n_frames = 1 + u.body.segments.len();
    loop {
        let mut added = false;
        for (f, g) in graphs.iter().enumerate() {
            if g.edges.is_empty() || targets.contains(&TargetSpec::Frame(f)) {
                continue;
            }
            let blocked: BTreeSet<u8> = targets
                .iter()
                .filter_map(|t| match *t {
                    TargetSpec::Member(tf, id) if tf == f => Some(id),
                    _ => None,
                })
                .collect();
            if blocked.is_empty()
                || g.anchors.is_empty()
                || g.anchors.iter().all(|a| blocked.contains(a))
            {
                continue;
            }
            let before = reachable_members(&g.anchors, &g.edges, &empty);
            let after = reachable_members(&g.anchors, &g.edges, &blocked);
            for m in before {
                if !after.contains(&m) && !blocked.contains(&m) {
                    targets.push(TargetSpec::Member(f, m));
                    added = true;
                }
            }
        }
        for seg_idx in 0..u.body.segments.len() {
            let cf = seg_idx + 1;
            if targets.contains(&TargetSpec::Frame(cf))
                || u.seg_gone.get(seg_idx).copied().unwrap_or(false)
            {
                continue;
            }
            let cj = u.body.segments[seg_idx].body.joints.as_deref();
            let socketed = cj.is_some_and(|j| !j.mount().is_empty());
            if !socketed {
                if let Some(pf) = anim_parent(u, seg_idx) {
                    if pf > 0 && pf < n_frames && targets.contains(&TargetSpec::Frame(pf)) {
                        targets.push(TargetSpec::Frame(cf));
                        added = true;
                    }
                }
                continue;
            }
            let Some(cj) = cj else {
                continue;
            };
            let Some(pf) = support_parent(u, seg_idx) else {
                continue;
            };
            let mut hit_mounts = 0usize;
            let mut surviving = 0usize;
            for &(p, q) in cj.mount() {
                if !cell_live(u, pf, p) || !cell_live(u, cf, q) {
                    continue;
                }
                if target_hit(u, &targets, pf, p) {
                    hit_mounts += 1;
                } else {
                    surviving += 1;
                }
            }
            if hit_mounts > 0 && surviving < usize::from(cj.mount_min.max(1)) {
                targets.push(TargetSpec::Frame(cf));
                added = true;
            }
        }
        if !added {
            break;
        }
        normalize_targets(&mut targets);
    }
    targets
}

fn discover_contacts(
    u: &RangeUnit,
    retention: Option<&RetentionMap>,
) -> (Vec<Contact>, Vec<Vec<u32>>, Vec<FrameGraph>) {
    let n_frames = 1 + u.body.segments.len();
    let mut counts: Vec<Vec<u32>> = Vec::with_capacity(n_frames);
    let mut frame_names: Vec<Vec<String>> = Vec::with_capacity(n_frames);
    for f in 0..n_frames {
        let gone = f > 0 && u.seg_gone.get(f - 1).copied().unwrap_or(false);
        let b = if f == 0 {
            &u.body
        } else {
            &u.body.segments[f - 1].body
        };
        let Some(j) = b.joints.as_deref() else {
            counts.push(vec![if gone { 0 } else { b.solid_count() }]);
            frame_names.push(vec![if f == 0 {
                "body".into()
            } else {
                format!("seg.{f}")
            }]);
            continue;
        };
        let names = j.names().to_vec();
        let mut c = vec![0u32; names.len()];
        if gone {
            // Segment detached during settle.
        } else if !j.has_seams() {
            c[0] = b.solid_count();
        } else {
            let v = &b.vol;
            for z in 0..v.nz {
                for y in 0..v.ny {
                    for x in 0..v.nx {
                        if v.get(usize::from(x), usize::from(y), usize::from(z)) {
                            c[usize::from(j.owner([x, y, z]))] += 1;
                        }
                    }
                }
            }
        }
        counts.push(c);
        frame_names.push(names);
    }
    let mut out = Vec::new();
    let mut graphs: Vec<FrameGraph> = Vec::with_capacity(n_frames);
    for f in 0..n_frames {
        let gone = f > 0 && u.seg_gone.get(f - 1).copied().unwrap_or(false);
        let b = if f == 0 {
            &u.body
        } else {
            &u.body.segments[f - 1].body
        };
        let Some(j) = b.joints.as_deref() else {
            graphs.push(FrameGraph {
                anchors: if gone { Vec::new() } else { vec![0] },
                edges: Vec::new(),
            });
            continue;
        };
        let names = &frame_names[f];
        let frame_ret = retention.and_then(|m| m.get(&f));
        if f > 0 && !j.mount().is_empty() {
            if let Some(pf) = support_parent(u, f - 1) {
                let p_base = &frame_names[pf][0];
                let c_base = &names[0];
                let (p0, q0) = j
                    .mount()
                    .iter()
                    .copied()
                    .find(|&(p, q)| cell_live(u, pf, p) && cell_live(u, f, q))
                    .unwrap_or(j.mount()[0]);
                let pm = &frame_names[pf][usize::from(owner_at(u, pf, p0))];
                let cm = &names[usize::from(j.owner(q0))];
                let faces: Vec<Face> = j
                    .mount()
                    .iter()
                    .map(|&(p, q)| Face {
                        a: (pf, p),
                        b: (f, q),
                        world: world_mid(u, (pf, p), (f, q)),
                    })
                    .collect();
                let mut aliases = Vec::new();
                for alias in [
                    format!("{p_base}+{c_base}"),
                    format!("{c_base}+{p_base}"),
                    format!("{pm}+{cm}"),
                    format!("{cm}+{pm}"),
                    cm.clone(),
                ] {
                    if !aliases.contains(&alias) {
                        aliases.push(alias);
                    }
                }
                out.push(Contact {
                    name: c_base.clone(),
                    ctype: "socket",
                    frame: f,
                    target_name: c_base.clone(),
                    targets: vec![TargetSpec::Frame(f)],
                    target_init: counts[f].iter().copied().sum(),
                    hold_min: j.mount_min.max(1),
                    faces,
                    core_spot: None,
                    aliases,
                    parent_frame: Some(pf),
                });
            }
        }
        let anchor = if f == 0 {
            let p = core_cell(u);
            if b.vol
                .get(usize::from(p[0]), usize::from(p[1]), usize::from(p[2]))
            {
                j.owner(p)
            } else {
                0
            }
        } else {
            j.mount().first().map_or(0, |&(_, q)| j.owner(q))
        };
        let anchors = if gone {
            Vec::new()
        } else if f == 0 {
            vec![anchor]
        } else if let Some(pf) = support_parent(u, f - 1) {
            let mut a: Vec<u8> = j
                .mount()
                .iter()
                .filter(|&&(p, q)| cell_live(u, pf, p) && cell_live(u, f, q))
                .map(|&(_, q)| j.owner(q))
                .collect();
            a.sort_unstable();
            a.dedup();
            if a.is_empty() {
                a.push(anchor);
            }
            a
        } else {
            vec![anchor]
        };
        let mut grouped: BTreeMap<(u8, u8), Vec<Face>> = BTreeMap::new();
        for &(p, axis) in j.pins() {
            let mut q = p;
            q[usize::from(axis)] += 1;
            let (oa, ob) = (j.owner(p), j.owner(q));
            let key = if oa < ob { (oa, ob) } else { (ob, oa) };
            grouped.entry(key).or_default().push(Face {
                a: (f, p),
                b: (f, q),
                world: world_mid(u, (f, p), (f, q)),
            });
        }
        let mut edges = Vec::new();
        let mut seams = Vec::with_capacity(grouped.len());
        for ((lo, hi), faces) in grouped {
            let (na, nb) = (&names[usize::from(lo)], &names[usize::from(hi)]);
            let rule = frame_ret.and_then(|rules| {
                rules.iter().find_map(|(p, c, m)| {
                    if p.as_str() == na.as_str() && c.as_str() == nb.as_str() {
                        Some((hi, (*m).max(1)))
                    } else if p.as_str() == nb.as_str() && c.as_str() == na.as_str() {
                        Some((lo, (*m).max(1)))
                    } else {
                        None
                    }
                })
            });
            let hold_min = rule.map_or(1, |(_, min_pins)| min_pins);
            let live_pins = faces
                .iter()
                .filter(|fc| cell_live(u, fc.a.0, fc.a.1) && cell_live(u, fc.b.0, fc.b.1))
                .count();
            if !gone && live_pins >= usize::from(hold_min) {
                edges.push((lo, hi));
            }
            seams.push((lo, hi, faces, rule, hold_min));
        }
        let dist = member_distances(&anchors, &edges, names.len());
        for (lo, hi, faces, rule, hold_min) in seams {
            let (na, nb) = (&names[usize::from(lo)], &names[usize::from(hi)]);
            let tgt = match rule {
                Some((child, _)) => child,
                None => {
                    let d_lo = dist[usize::from(lo)];
                    let d_hi = dist[usize::from(hi)];
                    if d_lo < d_hi {
                        hi
                    } else if d_hi < d_lo {
                        lo
                    } else if lo == anchor {
                        hi
                    } else if hi == anchor {
                        lo
                    } else {
                        hi
                    }
                }
            };
            let nt = &names[usize::from(tgt)];
            out.push(Contact {
                name: format!("{na}+{nb}"),
                ctype: "pin",
                frame: f,
                target_name: nt.clone(),
                targets: vec![TargetSpec::Member(f, tgt)],
                target_init: counts[f][usize::from(tgt)],
                hold_min,
                faces,
                core_spot: None,
                aliases: vec![format!("{nb}+{na}"), nt.clone()],
                parent_frame: None,
            });
        }
        graphs.push(FrameGraph { anchors, edges });
    }
    for c in &mut out {
        c.targets = expand_carried_targets(u, &graphs, std::mem::take(&mut c.targets));
        c.target_init = target_init_from_counts(&c.targets, &counts);
    }
    (out, counts, graphs)
}

fn core_contact(u: &RangeUnit, counts: &[Vec<u32>]) -> Contact {
    let b = &u.body;
    let p = core_cell(u);
    let spot = trunc_v3(cell_world(u.root_frame(usize::from(p[1])), p));
    let (target, tname, tinit) = if let Some(j) = b.joints.as_deref() {
        let id = if b
            .vol
            .get(usize::from(p[0]), usize::from(p[1]), usize::from(p[2]))
        {
            j.owner(p)
        } else {
            0
        };
        (
            TargetSpec::Member(0, id),
            j.names()[usize::from(id)].clone(),
            counts[0][usize::from(id)],
        )
    } else {
        (TargetSpec::Frame(0), "body".into(), b.solid_count())
    };
    Contact {
        name: "core".into(),
        ctype: "core",
        frame: 0,
        target_name: tname,
        targets: vec![target],
        target_init: tinit,
        hold_min: 0,
        faces: Vec::new(),
        core_spot: Some(spot),
        aliases: vec!["core".into()],
        parent_frame: None,
    }
}

fn pick_rep(contacts: &[Contact]) -> Option<usize> {
    contacts
        .iter()
        .position(|c| c.ctype == "socket" && c.parent_frame == Some(0))
        .or_else(|| contacts.iter().position(|c| c.ctype == "socket"))
        .or_else(|| {
            contacts
                .iter()
                .position(|c| c.frame == 0 && (c.target_name == "crown" || c.target_name == "roof"))
        })
        .or_else(|| contacts.iter().position(|c| c.frame == 0))
        .or_else(|| (!contacts.is_empty()).then_some(0))
}

fn dist2(a: [i32; 3], b: [i32; 3]) -> i64 {
    (0..3)
        .map(|k| (i64::from(a[k]) - i64::from(b[k])).pow(2))
        .sum()
}

fn pick_spots(c: &Contact, hits: usize, face_idx: Option<usize>) -> Vec<[i32; 3]> {
    if let Some(spot) = c.core_spot {
        return vec![spot; hits.max(1)];
    }
    if c.faces.is_empty() {
        return Vec::new();
    }
    if let Some(idx) = face_idx {
        return vec![c.faces[idx.min(c.faces.len() - 1)].world];
    }
    let mut pts: Vec<[i32; 3]> = c.faces.iter().map(|f| f.world).collect();
    pts.sort_unstable();
    pts.dedup();
    let n = pts.len() as i64;
    let sum: [i64; 3] = std::array::from_fn(|k| pts.iter().map(|p| i64::from(p[k])).sum());
    let cdist2 =
        |p: &[i32; 3]| -> i64 { (0..3).map(|k| (i64::from(p[k]) * n - sum[k]).pow(2)).sum() };
    if hits <= 1 || pts.len() <= 1 {
        return vec![*pts.iter().min_by_key(|p| (cdist2(p), **p)).unwrap()];
    }
    let k = hits.min(pts.len());
    let first = *pts.iter().max_by_key(|p| cdist2(p)).unwrap();
    let mut chosen = vec![first];
    while chosen.len() < k {
        let next = *pts
            .iter()
            .filter(|p| !chosen.contains(p))
            .max_by_key(|&&p| chosen.iter().map(|&q| dist2(p, q)).min().unwrap_or(0))
            .unwrap();
        chosen.push(next);
    }
    chosen
}

fn match_token(contacts: &[Contact], tok: &str) -> Vec<usize> {
    let exact: Vec<usize> = contacts
        .iter()
        .enumerate()
        .filter(|(_, c)| c.name.eq_ignore_ascii_case(tok))
        .map(|(i, _)| i)
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    let sock: Vec<usize> = contacts
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.ctype == "socket" && c.aliases.iter().any(|a| a.eq_ignore_ascii_case(tok))
        })
        .map(|(i, _)| i)
        .collect();
    if !sock.is_empty() {
        return sock;
    }
    let pin: Vec<usize> = contacts
        .iter()
        .enumerate()
        .filter(|(_, c)| c.aliases.iter().any(|a| a.eq_ignore_ascii_case(tok)))
        .map(|(i, _)| i)
        .collect();
    if !pin.is_empty() {
        return pin;
    }
    contacts
        .iter()
        .enumerate()
        .filter(|(_, c)| c.target_name.eq_ignore_ascii_case(tok))
        .map(|(i, _)| i)
        .collect()
}

fn resolve_plan(
    u: &RangeUnit,
    contacts: &[Contact],
    counts: &[Vec<u32>],
    graphs: &[FrameGraph],
    raw_tokens: &[String],
    hits: usize,
    with_core: bool,
    multi: bool,
    matched_tokens: &mut BTreeSet<usize>,
) -> Result<Vec<(Contact, Vec<[i32; 3]>)>, String> {
    let mut plan = Vec::new();
    for (ti, raw) in raw_tokens.iter().enumerate() {
        if raw.eq_ignore_ascii_case("rep") {
            let idx = pick_rep(contacts).ok_or_else(|| format!("{:?} has no contacts", u.kind))?;
            let c = contacts[idx].clone();
            let spots = pick_spots(&c, hits, None);
            matched_tokens.insert(ti);
            plan.push((c, spots));
        } else if raw.eq_ignore_ascii_case("all") || raw == "*" || raw.eq_ignore_ascii_case("seams")
        {
            if contacts.is_empty() {
                return Err(format!("{:?} has no contacts", u.kind));
            }
            matched_tokens.insert(ti);
            for c in contacts {
                plan.push((c.clone(), pick_spots(c, hits, None)));
            }
        } else if raw.eq_ignore_ascii_case("core") {
            let c = core_contact(u, counts);
            let spots = pick_spots(&c, hits, None);
            matched_tokens.insert(ti);
            plan.push((c, spots));
        } else if raw.contains('~') {
            let mut merged_faces = Vec::new();
            let mut seen_face = BTreeSet::new();
            let mut targets = Vec::new();
            let mut tnames = Vec::new();
            let mut seen_parts = BTreeSet::new();
            let mut hold_min = 0u16;
            let mut has_core = false;
            let mut spots = Vec::new();
            let mut first_frame = 0;
            let mut missing = false;
            for (pi, part) in raw.split('~').enumerate() {
                let part = part.trim();
                if part.is_empty() {
                    return Err(format!("empty contact in series '{raw}'"));
                }
                let (name, fidx) = match part.split_once('@') {
                    Some((n, idx)) => (
                        n,
                        Some(
                            idx.parse::<usize>()
                                .map_err(|_| format!("bad face index '{idx}'"))?,
                        ),
                    ),
                    None => (part, None),
                };
                let c = if name.eq_ignore_ascii_case("core") {
                    has_core = true;
                    core_contact(u, counts)
                } else {
                    let idxs = match_token(contacts, name);
                    if idxs.is_empty() {
                        if !multi {
                            return Err(format!("no contact '{name}' on {:?}", u.kind));
                        }
                        missing = true;
                        break;
                    }
                    contacts[idxs[0]].clone()
                };
                if pi == 0 {
                    first_frame = c.frame;
                }
                if seen_parts.insert((c.ctype, c.frame, c.name.clone())) {
                    hold_min = hold_min.saturating_add(c.hold_min);
                }
                for f in &c.faces {
                    if seen_face.insert((f.a, f.b)) {
                        merged_faces.push(f.clone());
                    }
                }
                targets.extend(c.targets.iter().copied());
                if !tnames.contains(&c.target_name) {
                    tnames.push(c.target_name.clone());
                }
                spots.extend(pick_spots(&c, hits, fidx));
            }
            if missing {
                continue;
            }
            if has_core {
                normalize_targets(&mut targets);
            } else {
                targets = expand_carried_targets(u, graphs, targets);
            }
            let target_init = target_init_from_counts(&targets, counts);
            matched_tokens.insert(ti);
            plan.push((
                Contact {
                    name: raw.clone(),
                    ctype: "series",
                    frame: first_frame,
                    target_name: tnames.join("+"),
                    targets,
                    target_init,
                    hold_min,
                    faces: merged_faces,
                    core_spot: None,
                    aliases: Vec::new(),
                    parent_frame: None,
                },
                spots,
            ));
        } else {
            let (name, fidx) = match raw.split_once('@') {
                Some((n, idx)) => (
                    n,
                    Some(
                        idx.parse::<usize>()
                            .map_err(|_| format!("bad face index '{idx}'"))?,
                    ),
                ),
                None => (raw.as_str(), None),
            };
            let idxs = match_token(contacts, name);
            if idxs.is_empty() {
                if !multi {
                    return Err(format!("no contact '{name}' on {:?}", u.kind));
                }
                continue;
            }
            matched_tokens.insert(ti);
            for idx in idxs {
                let c = contacts[idx].clone();
                let spots = pick_spots(&c, hits, fidx);
                plan.push((c, spots));
            }
        }
    }
    if with_core && !plan.is_empty() && !plan.iter().any(|(c, _)| c.ctype == "core") {
        let c = core_contact(u, counts);
        let spots = pick_spots(&c, hits, None);
        plan.push((c, spots));
    }
    Ok(plan)
}

fn required_blasts(planned: usize, steps: usize, gap: usize) -> usize {
    if planned == 0 {
        0
    } else if gap == 0 {
        planned.min(steps.saturating_add(1))
    } else {
        planned.min(1 + steps.saturating_sub(1) / gap)
    }
}

fn run_trial(
    base: &BlastRange,
    snap: &mut Option<Vec<u8>>,
    kind: Kind,
    opts: &Opts,
    large: bool,
    require_joints: bool,
    contact: &Contact,
    spots: &[[i32; 3]],
    out: &mut impl Write,
) -> Result<usize, String> {
    let center = unit_center(&base.units[0]);
    let fired: Vec<[i32; 3]> = spots
        .iter()
        .map(|&p| shift_spot(center, p, opts.graze, opts.bias))
        .collect();
    let steps = opts.steps.unwrap_or_else(|| {
        40.max(
            fired
                .len()
                .saturating_sub(1)
                .saturating_mul(opts.gap)
                .saturating_add(20),
        )
    });
    let required = required_blasts(fired.len(), steps, opts.gap);
    let standoff = if spots.is_empty() {
        0.0
    } else {
        spots
            .iter()
            .zip(&fired)
            .map(|(&a, &b)| (dist2(a, b) as f64).sqrt())
            .sum::<f64>()
            / spots.len() as f64
    };
    let anchor0 = spots.first().copied().unwrap_or([0, 0, 0]);
    let blast0 = fired.first().copied().unwrap_or([0, 0, 0]);
    let mut trial_failures = 0usize;

    for &power in &opts.powers {
        let mut r = clone_range(base, snap, kind, opts, large, require_joints)?;
        let before = material(&r);
        let pre_ledger_ok = r.matter.economy.ledger.balanced();
        let pre_rem = range_removed(&r);
        let pre_det = range_detached(&r);
        let pre_clean = r.units.iter().all(|u| {
            u.removed.is_empty() && u.seg_removed.is_empty() && !u.seg_gone.iter().any(|&g| g)
        });
        let pre_ids: BTreeSet<u64> = r
            .matter
            .debris
            .fragments
            .iter()
            .filter(|f| f.paint.is_some())
            .map(|f| f.id)
            .collect();
        let n_frames = 1 + r.units[0].body.segments.len();
        let frame_has_target: Vec<bool> = (0..n_frames)
            .map(|f| {
                contact.targets.iter().any(|t| {
                    matches!(*t, TargetSpec::Frame(tf) | TargetSpec::Member(tf, _) if tf == f)
                })
            })
            .collect();
        let mut prev_frame_solid: Vec<u32> = (0..n_frames)
            .map(|f| frame_solid(&r.units[0], f))
            .collect();
        let mut prev_frame_target: Vec<u64> = (0..n_frames)
            .map(|f| {
                if frame_has_target[f] {
                    frame_target_live(&r.units[0], &contact.targets, f)
                } else {
                    0
                }
            })
            .collect();
        let mut prev_all = before;
        let mut prev_target: u64 = prev_frame_target.iter().sum();
        let init_ok = prev_target == u64::from(contact.target_init);
        let mut mono_ok = true;
        let mut sent = usize::from(!fired.is_empty() && r.scenario_charge(fired[0], power));
        let mut last = 0usize;
        let mut seen_frags: BTreeMap<u64, SeenFrag> = BTreeMap::new();
        let mut ke_launch = 0.0_f64;
        let mut max_kick = (0.0_f64, 0.0_f64);
        let mut prev_push = r.units[0].last_push;
        let mut hull_ns = 0u64;
        let mut flying_max = 0usize;
        let mut dead = 0usize;
        let mut best_t_drop = (0u64, 0usize);
        let mut best_a_drop = (0u64, 0usize);

        for step in 1..=steps {
            if sent < fired.len()
                && (sent == 0 || step > last.saturating_add(opts.gap))
                && r.scenario_charge(fired[sent], power)
            {
                last = step - 1;
                sent += 1;
            }
            r.step();
            let u = &r.units[0];
            if let Some(p) = u.last_push {
                if Some(p) != prev_push {
                    hull_ns = hull_ns.saturating_add(p.3);
                    prev_push = Some(p);
                }
            }
            let cur_all = material(&r);
            if cur_all > prev_all {
                mono_ok = false;
            }
            let da = prev_all.saturating_sub(cur_all);
            prev_all = cur_all;
            let mut cur_target = 0u64;
            for f in 0..n_frames {
                if !frame_has_target[f] {
                    continue;
                }
                let s = frame_solid(u, f);
                if s != prev_frame_solid[f] {
                    prev_frame_solid[f] = s;
                    prev_frame_target[f] = frame_target_live(u, &contact.targets, f);
                }
                cur_target += prev_frame_target[f];
            }
            if cur_target > prev_target {
                mono_ok = false;
            }
            let dt = prev_target.saturating_sub(cur_target);
            prev_target = cur_target;
            if dt > best_t_drop.0 {
                best_t_drop = (dt, step);
            }
            if da > best_a_drop.0 {
                best_a_drop = (da, step);
            }
            if !u.status.alive && dead == 0 {
                dead = step;
            }
            let mut flying_now = 0usize;
            for f in &r.matter.debris.fragments {
                if f.paint.is_none() || pre_ids.contains(&f.id) {
                    continue;
                }
                flying_now += usize::from(!f.resting);
                if let Some(sf) = seen_frags.get_mut(&f.id) {
                    sf.last_count = f.count;
                } else {
                    let (vx, vy, vz) = (
                        fx_f64(f.velocity.x),
                        fx_f64(f.velocity.y),
                        fx_f64(f.velocity.z),
                    );
                    let v2 = vx * vx + vy * vy + vz * vz;
                    let spd = v2.sqrt();
                    let ke = 0.5 * (f.mass_g as f64 * 1e-3) * v2;
                    ke_launch += ke;
                    if spd > max_kick.0 {
                        max_kick = (spd, vy);
                    }
                    let mut frag_chunk_ok = true;
                    let mut target_hits = Vec::new();
                    let mut total_hit = 0u32;
                    if let Some(c) = &f.chunk {
                        if c.cells.len() > usize::try_from(f.count).unwrap_or(usize::MAX) {
                            frag_chunk_ok = false;
                        }
                        let frame = c.segment.map_or(0, |s| usize::from(s) + 1);
                        if contact.targets.contains(&TargetSpec::Frame(frame)) {
                            let hit = c.cells.len() as u32;
                            if hit > 0 {
                                target_hits.push((TargetSpec::Frame(frame), hit));
                                total_hit = hit;
                            }
                        } else {
                            for &t in &contact.targets {
                                if let TargetSpec::Member(tf, id) = t {
                                    if tf != frame {
                                        continue;
                                    }
                                    let hit = c
                                        .cells
                                        .iter()
                                        .filter(|&&p| owner_at(u, frame, p) == id)
                                        .count() as u32;
                                    if hit > 0 {
                                        target_hits.push((t, hit));
                                        total_hit += hit;
                                    }
                                }
                            }
                        }
                    }
                    seen_frags.insert(
                        f.id,
                        SeenFrag {
                            init_count: f.count,
                            last_count: f.count,
                            kick_v: spd,
                            kick_vy: vy,
                            chunk_ok: frag_chunk_ok,
                            target_hits,
                            total_hit,
                        },
                    );
                }
            }
            flying_max = flying_max.max(flying_now);
        }

        let u = &r.units[0];
        let pins_left = contact
            .faces
            .iter()
            .filter(|f| cell_live(u, f.a.0, f.a.1) && cell_live(u, f.b.0, f.b.1))
            .count();
        let after = material(&r);
        let post_rem = range_removed(&r);
        let post_det = range_detached(&r);
        let d_root_rem = post_rem.0.saturating_sub(pre_rem.0);
        let d_seg_rem = post_rem.1.saturating_sub(pre_rem.1);
        let d_root_det = post_det.0.saturating_sub(pre_det.0);
        let d_seg_det = post_det.1.saturating_sub(pre_det.1);
        let d_detached = d_root_det + d_seg_det;
        let d_annihilated =
            d_root_rem.saturating_sub(d_root_det) + d_seg_rem.saturating_sub(d_seg_det);
        let mut live_ids: BTreeSet<u64> = BTreeSet::new();
        let mut flying = 0usize;
        let mut active_frag_cells = 0u64;
        for f in &r.matter.debris.fragments {
            if f.paint.is_none() || pre_ids.contains(&f.id) {
                continue;
            }
            live_ids.insert(f.id);
            flying += usize::from(!f.resting);
            active_frag_cells += u64::from(f.count);
        }
        let pieces = seen_frags.len();
        let mut retired_frag_cells = 0u64;
        let mut chunk_ok = true;
        let mut best_per_target: BTreeMap<TargetSpec, (u32, u32, u64)> = BTreeMap::new();
        let mut best_overall: (u32, u32, Option<u64>) = (0, 0, None);
        for (&id, sf) in &seen_frags {
            if !live_ids.contains(&id) {
                retired_frag_cells += u64::from(sf.last_count);
            }
            if !sf.chunk_ok {
                chunk_ok = false;
            }
            for &(t, hit) in &sf.target_hits {
                let entry = best_per_target.entry(t).or_insert((0, 0, 0));
                if hit > entry.0 || (hit == entry.0 && hit > 0 && sf.init_count > entry.1) {
                    *entry = (hit, sf.init_count, id);
                }
            }
            if sf.total_hit > best_overall.0
                || (sf.total_hit == best_overall.0
                    && sf.total_hit > 0
                    && sf.init_count > best_overall.1)
            {
                best_overall = (sf.total_hit, sf.init_count, Some(id));
            }
        }
        let coherent: u32 = best_per_target.values().map(|&(hit, _, _)| hit).sum();
        let winning_ids: BTreeSet<u64> = best_per_target
            .values()
            .filter(|&&(hit, _, _)| hit > 0)
            .map(|&(_, _, id)| id)
            .collect();
        let best_chunk: u32 = winning_ids
            .iter()
            .filter_map(|id| seen_frags.get(id).map(|sf| sf.init_count))
            .sum();
        let best_id = best_overall.2;
        let total_lost = before.saturating_sub(after);
        let target_live = prev_target;
        let target_lost = u64::from(contact.target_init).saturating_sub(target_live);
        let chipped = target_lost.saturating_sub(u64::from(coherent));
        let carried = if contact.target_init > 0 {
            f64::from(coherent) / f64::from(contact.target_init)
        } else {
            0.0
        };
        let other_lost = total_lost.saturating_sub(target_lost);
        let ledger_ok = pre_ledger_ok && r.matter.economy.ledger.balanced();
        let inventory_ok = !pre_clean
            || (d_annihilated.saturating_add(active_frag_cells) <= total_lost
                && d_detached <= total_lost);
        let accounting_ok = init_ok
            && mono_ok
            && chunk_ok
            && target_live <= u64::from(contact.target_init)
            && target_lost <= total_lost
            && u64::from(coherent) <= target_lost;
        let inv_ok = ledger_ok && inventory_ok && accounting_ok;
        let blasts_ok = sent >= required;
        if !inv_ok {
            trial_failures += 1;
            eprintln!(
                "error: invariant mismatch {kind:?} {} power={power}: before={before} after={after} active_frags={active_frag_cells} retired_frags={retired_frag_cells} detached={d_detached} sink={d_annihilated} ledger_ok={ledger_ok} inventory_ok={inventory_ok} init_ok={init_ok} mono_ok={mono_ok} chunk_ok={chunk_ok} target_init={} target_live={target_live} target_lost={target_lost} total_lost={total_lost} coherent={coherent}",
                contact.name, contact.target_init
            );
        }
        if !blasts_ok {
            trial_failures += 1;
            eprintln!(
                "error: unsent blast {kind:?} {} power={power}: sent={sent} required={required} planned={} target={:?}",
                contact.name,
                fired.len(),
                fired.get(sent)
            );
        }
        let loss_step = if best_t_drop.0 > 0 {
            best_t_drop.1
        } else {
            best_a_drop.1
        };
        let (kick_v, kick_vy) = best_id
            .and_then(|id| seen_frags.get(&id).map(|sf| (sf.kick_v, sf.kick_vy)))
            .unwrap_or(max_kick);
        writeln!(
            out,
            "{kind:?},{},{},{},{power},{sent}/{},{steps},{},{pins_left},{before},{after},{},{},{target_live},{coherent},{chipped},{carried:.3},{best_chunk},{other_lost},{pieces},{flying},{flying_max},{dead},{loss_step},{ke_launch:.2},{kick_v:.3},{kick_vy:.3},{hull_ns},{},{standoff:.2},{},{},{},{},{},{},{active_frag_cells},{retired_frag_cells},{d_detached},{d_annihilated}",
            contact.name,
            contact.ctype,
            contact.target_name,
            fired.len(),
            contact.faces.len(),
            u8::from(inv_ok),
            contact.target_init,
            contact.hold_min,
            blast0[0],
            blast0[1],
            blast0[2],
            anchor0[0],
            anchor0[1],
            anchor0[2],
        )
        .map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
    }
    Ok(trial_failures)
}

fn main() {
    let opts = match parse_opts() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}");
            usage();
            process::exit(2);
        }
    };
    let raw_tokens: Vec<String> = opts
        .selector
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if !opts.list && raw_tokens.is_empty() {
        eprintln!("error: contact selector is empty");
        usage();
        process::exit(2);
    }
    let only_core = !opts.list && raw_tokens.iter().all(|t| t.eq_ignore_ascii_case("core"));
    let stdout = io::stdout();
    let mut out = stdout.lock();
    if opts.list {
        let _ = writeln!(
            out,
            "kind,contact,ctype,frame,target,pins,target_cells,rep,hold_min"
        );
        let _ = out.flush();
    } else {
        let _ = writeln!(
            out,
            "kind,contact,ctype,target,power,hits,steps,pins_init,pins_left,before,after,inv_ok,target_init,target_live,coherent,chipped,carried,chunk_cells,other_lost,pieces,flying,flying_max,dead,loss_step,ke_launch,kick_v,kick_vy,hull_ns,hold_min,standoff,blast_x,blast_y,blast_z,anchor_x,anchor_y,anchor_z,frag_cells,retired_cells,detached_cells,sink_cells"
        );
        let _ = out.flush();
    }
    let multi = opts.kinds.len() > 1;
    let mut matched_tokens: BTreeSet<usize> = BTreeSet::new();
    let mut ran = 0usize;
    let mut failures = 0usize;
    for &kind in &opts.kinds {
        let meta = load_assembly(kind);
        if opts.scene.is_none() && meta.is_none() {
            if opts.all_kinds {
                continue;
            }
            eprintln!("error {kind:?}: no registered assembly");
            failures += 1;
            if !multi {
                process::exit(1);
            }
            continue;
        }
        if opts.all_kinds
            && !only_core
            && meta.as_ref().and_then(|m| m.has_contacts) == Some(false)
        {
            eprintln!("skip {kind:?}: no joint contacts");
            continue;
        }
        let large_hint = is_large_kind(kind, meta.as_ref());
        let require_joints = !only_core;
        let (base, used_large) = match build_field(
            kind,
            opts.scene.as_deref(),
            opts.at,
            opts.settle,
            large_hint,
            require_joints,
        ) {
            Ok(res) => res,
            Err(e) => {
                eprintln!("error {kind:?}: {e}");
                failures += 1;
                if !multi {
                    process::exit(1);
                }
                continue;
            }
        };
        let (contacts, counts, graphs) =
            discover_contacts(&base.units[0], meta.as_ref().map(|m| &m.retention));
        if opts.list {
            if contacts.is_empty() {
                if opts.all_kinds {
                    eprintln!("skip {kind:?}: no joint contacts");
                    continue;
                }
                eprintln!("error {kind:?}: no contacts discovered");
                failures += 1;
            }
            let rep = pick_rep(&contacts);
            for (i, c) in contacts.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "{kind:?},{},{},{},{},{},{},{},{}",
                    c.name,
                    c.ctype,
                    c.frame,
                    c.target_name,
                    c.faces.len(),
                    c.target_init,
                    u8::from(rep == Some(i)),
                    c.hold_min
                );
            }
            let _ = out.flush();
            ran += 1;
            continue;
        }
        if opts.all_kinds && !only_core && contacts.is_empty() {
            eprintln!("skip {kind:?}: no joint contacts");
            continue;
        }
        let plan = match resolve_plan(
            &base.units[0],
            &contacts,
            &counts,
            &graphs,
            &raw_tokens,
            opts.hits,
            opts.with_core,
            multi,
            &mut matched_tokens,
        ) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("error {kind:?}: {e}");
                failures += 1;
                if !multi {
                    process::exit(1);
                }
                continue;
            }
        };
        if plan.is_empty() {
            eprintln!(
                "skip {kind:?}: no contacts matched selector '{}'",
                opts.selector
            );
            continue;
        }
        let mut snap = Some(base.snapshot());
        for (contact, spots) in &plan {
            match run_trial(
                &base,
                &mut snap,
                kind,
                &opts,
                used_large,
                require_joints,
                contact,
                spots,
                &mut out,
            ) {
                Ok(trial_fails) => failures += trial_fails,
                Err(e) => {
                    eprintln!("error {kind:?} {}: {e}", contact.name);
                    failures += 1;
                    if !multi {
                        process::exit(1);
                    }
                }
            }
        }
        ran += 1;
    }
    if !opts.list {
        for (ti, tok) in raw_tokens.iter().enumerate() {
            if !matched_tokens.contains(&ti) {
                eprintln!("error: contact selector '{tok}' matched no kinds");
                failures += 1;
            }
        }
    }
    if ran == 0 {
        eprintln!("error: no registered kinds matched");
        process::exit(1);
    }
    if failures > 0 {
        eprintln!("error: {failures} calibration failure(s) recorded");
        process::exit(1);
    }
}
