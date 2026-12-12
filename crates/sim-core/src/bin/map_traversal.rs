use modding::range::{RangeLayout, RangeUnitKind};
use sim_core::blast::BlastRange;

fn kind(name: &str) -> RangeUnitKind {
    match name {
        "tank" => RangeUnitKind::Tank,
        "strider" => RangeUnitKind::Strider,
        "spider" => RangeUnitKind::Spider,
        "artillery" => RangeUnitKind::Artillery,
        "artillery-t2" => RangeUnitKind::ArtilleryT2,
        "lightning" => RangeUnitKind::LightningTank,
        "eidolon" => RangeUnitKind::EidolonTank,
        "walker04" => RangeUnitKind::Walker04,
        "commander" => RangeUnitKind::Commander,
        "crawler" => RangeUnitKind::Crawler,
        "skoba" => RangeUnitKind::SkobaDrone,
        other => panic!("unknown mobile kind {other}"),
    }
}
fn route(name: &str) -> ([i32; 3], Vec<[i32; 2]>) {
    match name {
        "west" => (
            [3700, 256, 3600],
            vec![
                [3700, 3900],
                [3700, 4700],
                [3700, 5500],
                [3700, 6200],
                [3700, 6500],
            ],
        ),
        "east" => (
            [6300, 256, 3600],
            vec![
                [6300, 3900],
                [6300, 4700],
                [6300, 5500],
                [6300, 6200],
                [6300, 6500],
            ],
        ),
        "neck" => (
            [5000, 256, 3600],
            vec![
                [5000, 3900],
                [5000, 4400],
                [5000, 4900],
                [5000, 5400],
                [5000, 5900],
                [5000, 6200],
                [5000, 6500],
            ],
        ),
        "sw-descend" => (
            [400, 256, 3000],
            vec![[1000, 3350], [1600, 3700], [2200, 4050], [2800, 5000]],
        ),
        "nw-descend" => (
            [400, 256, 7000],
            vec![[1000, 6650], [1600, 6300], [2200, 5950], [2800, 4800]],
        ),
        "se-descend" => (
            [9600, 256, 3000],
            vec![[9000, 3350], [8400, 3700], [7800, 4050], [7200, 5000]],
        ),
        "ne-descend" => (
            [9600, 256, 7000],
            vec![[9000, 6650], [8400, 6300], [7800, 5950], [7200, 4800]],
        ),
        "sw-ascend" => (
            [2800, 32, 4800],
            vec![[2200, 4050], [1600, 3700], [1000, 3350], [400, 3000]],
        ),
        "nw-ascend" => (
            [2800, 32, 5200],
            vec![[2200, 5950], [1600, 6300], [1000, 6650], [400, 7000]],
        ),
        "se-ascend" => (
            [7200, 32, 4800],
            vec![[7800, 4050], [8400, 3700], [9000, 3350], [9600, 3000]],
        ),
        "ne-ascend" => (
            [7200, 32, 5200],
            vec![[7800, 5950], [8400, 6300], [9000, 6650], [9600, 7000]],
        ),
        "neck-mid" => ([5000, 256, 3900], vec![[5000, 4400]]),
        "west-mid" => ([3700, 256, 4700], vec![[3700, 5500]]),
        "west-cross" => (
            [400, 256, 3000],
            vec![
                [1000, 3350],
                [1600, 3700],
                [2200, 4050],
                [2800, 5000],
                [2800, 5600],
                [2600, 5700],
                [2200, 5950],
                [1600, 6300],
                [1000, 6650],
                [400, 7000],
            ],
        ),
        "east-cross" => (
            [9600, 256, 3000],
            vec![
                [9000, 3350],
                [8400, 3700],
                [7800, 4050],
                [7200, 5000],
                [7200, 5600],
                [7400, 5700],
                [7800, 5950],
                [8400, 6300],
                [9000, 6650],
                [9600, 7000],
            ],
        ),
        "full-neck" => (
            [1200, 256, 1500],
            vec![[5000, 3600], [5000, 6500], [8800, 8500]],
        ),
        other => panic!("unknown traversal route {other}"),
    }
}
fn alpine_route(name: &str) -> ([i32; 3], Vec<[i32; 2]>) {
    let (spawn, points) = match name {
        "west" | "east" => (
            [3480, 3835],
            vec![[3480, 4250], [3480, 4850], [3480, 5450], [3480, 6120]],
        ),
        "valley" => (
            [5000, 3610],
            vec![[4980, 4380], [5000, 5000], [5020, 5620], [5000, 6360]],
        ),
        "west-flank" | "east-flank" => (
            [430, 3350],
            vec![[320, 4600], [285, 5590], [575, 6630], [600, 7580]],
        ),
        "west-quarry" | "east-quarry" => ([3480, 3835], vec![[2060, 4790]]),
        other => panic!("unknown alpine traversal route {other}"),
    };
    let rotate = matches!(name, "east" | "east-flank" | "east-quarry");
    let orient = |[x, z]: [i32; 2]| if rotate { [10000 - x, 10000 - z] } else { [x, z] };
    let [x, z] = orient(spawn);
    ([x, 280, z], points.into_iter().map(orient).collect())
}

fn junction_route(name: &str) -> ([i32; 3], Vec<[i32; 2]>) {
    let (spawn, points) = match name {
        "main" => (
            [1350, 1450],
            vec![
                [1600, 2200],
                [1500, 2900],
                [1300, 3448],
                [3000, 3448],
                [4450, 3448],
                [4600, 4000],
                [4800, 4500],
                [5000, 5000],
                [5000, 5850],
                [5400, 6000],
                [5550, 6552],
                [7000, 6552],
                [8700, 6552],
                [8500, 7100],
                [8400, 7800],
                [8650, 8550],
            ],
        ),
        "outer-west" | "outer-east" => (
            [1350, 1450],
            vec![
                [800, 2400],
                [650, 3600],
                [650, 5200],
                [900, 6800],
                [1700, 7900],
                [3000, 8000],
                [4200, 7600],
                [5700, 7900],
                [6900, 8150],
                [8300, 8600],
                [8650, 8550],
            ],
        ),
        "quarry-west" => ([650, 5200], vec![[2250, 4900]]),
        "quarry-east" => ([9350, 4800], vec![[7440, 4600]]),
        other => panic!("unknown ore-junction traversal route {other}"),
    };
    let rotate = name == "outer-east";
    let orient = |[x, z]: [i32; 2]| if rotate { [10000 - x, 10000 - z] } else { [x, z] };
    let [x, z] = orient(spawn);
    let height = if name.starts_with("quarry-") { 272 } else { 256 };
    ([x, height, z], points.into_iter().map(orient).collect())
}

fn check_quarry_target(sim: &BlastRange, [x, z]: [i32; 2]) {
    let layout = sim.layout.as_ref().expect("authored quarry layout");
    let rim = layout.ground_level;
    let floor = layout
        .canyons
        .iter()
        .filter_map(|cut| cut.floor(x, z, rim))
        .min()
        .expect("quarry target lies inside the cut");
    assert!(rim - floor >= 180, "target is on a quarry terrace");
    let material = |y| sim_core::blast::material(&sim.world, [x, y, z]);
    assert_ne!(material(floor - 1), 0, "quarry floor must be solid");
    assert!((floor..=rim).all(|y| material(y) == 0), "quarry target is covered");
}

fn wind_route(name: &str) -> ([i32; 3], Vec<[i32; 2]>) {
    let (spawn, points) = match name {
        "main" => (
            [1400, 8500],
            vec![
                [2200, 8800],
                [3200, 8600],
                [3600, 8400],
                [3600, 6900],
                [3600, 5400],
                [4200, 5900],
                [5000, 6100],
                [5000, 5600],
                [5000, 5000],
                [5000, 4400],
                [5000, 3900],
                [5700, 4200],
                [6400, 4600],
                [6400, 3100],
                [6400, 1600],
                [7400, 1600],
                [8600, 1500],
            ],
        ),
        "outer-west" | "outer-east" => (
            [1400, 8500],
            vec![
                [800, 7800],
                [700, 6500],
                [900, 5200],
                [500, 4000],
                [700, 2700],
                [1600, 1800],
                [3000, 1200],
                [5000, 1000],
                [7000, 1200],
                [8600, 1500],
            ],
        ),
        "quarry-south" | "quarry-north" => ([1800, 8500], vec![[3000, 6900]]),
        other => panic!("unknown wind-ridge traversal route {other}"),
    };
    let rotate = matches!(name, "outer-east" | "quarry-north");
    let orient = |[x, z]: [i32; 2]| if rotate { [10000 - x, 10000 - z] } else { [x, z] };
    let [x, z] = orient(spawn);
    ([x, 256, z], points.into_iter().map(orient).collect())
}

fn check_closed_quarry(sim: &mut BlastRange, target: [i32; 2], ticks: u32) {
    check_quarry_target(sim, target);
    if !sim.order_move(target) {
        println!("Quarry order rejected at {target:?}");
        return;
    }
    for _ in 0..ticks {
        sim.step();
        let height = sim.gun.motion.pos[1].to_int_trunc();
        assert!(height >= 224, "entered the quarry on a ground move: y={height}");
        if sim.gun.motion.destination.is_none() && !sim.gun.motion.searching() {
            println!("Quarry order ended outside the cut");
            return;
        }
    }
    let motion = &sim.gun.motion;
    println!(
        "Quarry stayed inaccessible for {ticks} ticks; destination={:?} searching={} blocked={}",
        motion.destination,
        motion.searching(),
        motion.blocked
    );
}

fn inspect_stall(sim: &BlastRange, target: [i32; 2]) {
    let config = modding::navigation::Navigation::from_ron(include_str!(
        "../../../../data/range-navigation.ron"
    ))
    .expect("navigation config");
    let motion = &sim.gun.motion;
    let mut shape = motion.probe_shape(&sim.gun.body);
    shape.span += config.plan_margin;
    let from = [motion.pos[0], motion.pos[2]];
    let delta = [
        fx::Fx::from_int(target[0]).sub(from[0]),
        fx::Fx::from_int(target[1]).sub(from[1]),
    ];
    let yaw = fx::angle::atan2(delta[1].raw(), delta[0].raw());
    println!(
        "INSPECT from={:?} target={target:?} head={} target_head={yaw} drive={:?} units={} removed={} shape={shape:?}",
        from.map(fx::Fx::to_int_trunc),
        motion.drive.head,
        motion.drive,
        sim.units.len(),
        sim.removed
    );
    for with_rubble in [false, true] {
        let mut probe =
            nav::vehicle::Probe::for_search(&sim.world, &config.fell.materials, Default::default());
        if with_rubble {
            probe = probe.with_rubble(&sim.rubble);
        }
        let turn = fx::angle::diff(yaw, motion.drive.head);
        let turns = ((i64::from(turn.abs()) * i64::from(shape.half[0] + shape.half[1]) * 7
            + i64::from(fx::angle::FULL)
            - 1)
            / i64::from(fx::angle::FULL))
        .max(1) as i32;
        let steps = delta
            .map(|v| v.abs())
            .into_iter()
            .max()
            .unwrap()
            .to_int_trunc()
            .max(1);
        let mut previous = probe.pose(from, motion.drive.head, shape);
        for step in 1..=turns + steps {
            let (at, head) = if step <= turns {
                (
                    from,
                    fx::angle::norm(motion.drive.head + turn * step / turns),
                )
            } else {
                let f = fx::Fx::from_ratio(step - turns, steps);
                (
                    [from[0].add(delta[0].mul(f)), from[1].add(delta[1].mul(f))],
                    yaw,
                )
            };
            let next = probe.pose(at, head, shape);
            if next.refused()
                || next.height.sub(previous.height).abs() > fx::Fx::from_int(shape.step)
            {
                println!(
                    "INSPECT rubble={with_rubble} refused_at={:?} head={head} pose={next:?} previous={previous:?}",
                    at.map(fx::Fx::to_int_trunc)
                );
                break;
            }
            previous = next;
            if step == turns + steps {
                println!("INSPECT rubble={with_rubble} direct_clear=true");
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let value = |key: &str| {
        args.windows(2)
            .find(|pair| pair[0] == key)
            .map(|pair| pair[1].clone())
    };
    let route_name = value("--route").expect("--route");
    let kind_name = value("--kind").expect("--kind or all");
    let kinds: Vec<RangeUnitKind> = if kind_name == "all" {
        RangeUnitKind::ALL
            .into_iter()
            .filter(|kind| !kind.emplacement())
            .collect()
    } else {
        vec![kind(&kind_name)]
    };
    let map = value("--map");
    let (path, (spawn, points)) = match map.as_deref() {
        None | Some("quarries") => ("data/range-quarries.ron", route(&route_name)),
        Some("alpine") => ("data/range-alpine-pass.ron", alpine_route(&route_name)),
        Some("junction") => ("data/range-ore-junction.ron", junction_route(&route_name)),
        Some("wind") => ("data/range-wind-ridge.ron", wind_route(&route_name)),
        Some(other) => panic!("unknown traversal map {other}"),
    };
    let source = std::fs::read_to_string(path).expect("traversal map");
    let base = RangeLayout::from_ron(&source).expect("valid traversal map");
    let max_ticks: u32 = value("--ticks")
        .map(|v| v.parse().expect("integer tick budget"))
        .unwrap_or(6000);
    let trace: u32 = value("--trace")
        .map(|v| v.parse().expect("integer trace interval"))
        .unwrap_or(0);
    let mut failures = 0usize;
    for kind in kinds {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut layout = base.clone();
            layout.battle = false;
            layout.gun_point = false;
            layout.gun_kind = kind;
            layout.gun = spawn;
            layout.units.clear();
            layout.unit_yaws.clear();
            layout.ready = None;
            let config = modding::explosion::ExplosionConfig::from_ron(include_str!(
                "../../../../data/explosion.ron"
            ))
            .expect("weapon config");
            let mut sim = BlastRange::with_layout(config, layout)
                .unwrap_or_else(|error| panic!("{kind_name} {route_name} spawn: {error}"));
            sim.control();
            sim.set_physics_workers(1);
            sim.set_navigation_workers(1);
            for _ in 0..60 {
                sim.step();
            }
            let start = std::time::Instant::now();
            if matches!(
                route_name.as_str(),
                "west-quarry"
                    | "east-quarry"
                    | "quarry-west"
                    | "quarry-east"
                    | "quarry-south"
                    | "quarry-north"
            ) {
                check_closed_quarry(&mut sim, points[0], max_ticks);
                println!(
                    "PASS kind={kind:?} route={route_name} elapsed_ms={}",
                    start.elapsed().as_millis()
                );
                return;
            }
            for (leg, target) in points.iter().enumerate() {
                assert!(
                    sim.order_move(*target),
                    "{kind:?} {route_name} leg {leg} rejected order to {target:?}"
                );
                let mut arrived = None;
                for tick in 1..=max_ticks {
                    sim.step();
                    if trace > 0 && tick % trace == 0 {
                        let m = &sim.gun.motion;
                        println!(
                            "TRACE kind={kind:?} route={route_name} leg={leg} tick={tick} pos={:?} next={:?} cursor={} path={} searching={} blocked={} plan={:?}",
                            m.pos.map(fx::Fx::to_int_trunc),
                            m.path.get(m.cursor),
                            m.cursor,
                            m.path.len(),
                            m.searching(),
                            m.blocked,
                            m.last_plan
                        );
                        std::io::Write::flush(&mut std::io::stdout()).ok();
                    }
                    if sim.gun.motion.destination.is_none() && !sim.gun.motion.searching() {
                        arrived = Some(tick);
                        break;
                    }
                }
                let at = sim.gun.motion.pos.map(fx::Fx::to_int_trunc);
                println!(
                    "kind={kind:?} route={route_name} leg={leg} target={target:?} arrived={arrived:?} at={at:?} blocked={} partial={}",
                    sim.gun.motion.blocked, sim.gun.motion.partial_path
                );
                if arrived.is_none() && args.iter().any(|arg| arg == "--inspect") {
                    inspect_stall(&sim, *target);
                }
                assert!(
                    arrived.is_some(),
                    "{kind:?} {route_name} leg {leg} did not arrive; at={at:?} blocked={} partial={} searching={}",
                    sim.gun.motion.blocked,
                    sim.gun.motion.partial_path,
                    sim.gun.motion.searching()
                );
                if matches!(map.as_deref(), Some("alpine" | "junction" | "wind")) {
                    // A stopped partial path or a snapped destination on the rim
                    // has not reached the requested point on the route.
                    assert!(
                        !sim.gun.motion.partial_path
                            && (at[0] - target[0]).abs() <= 48
                            && (at[2] - target[1]).abs() <= 48
                            && (at[1] - spawn[1]).abs() <= 48,
                        "{kind:?} {route_name} leg {leg} stopped outside the crossing at {at:?}"
                    );
                }
                if arrived.is_some() {
                    for _ in 0..180 {
                        if sim.gun.motion.drive.vel == fx::Fx::ZERO
                            && sim.gun.motion.drive.yaw_rate == 0
                        {
                            break;
                        }
                        sim.step();
                    }
                    for _ in 0..20 {
                        sim.step();
                    }
                }
            }
            println!(
                "PASS kind={kind:?} route={route_name} elapsed_ms={}",
                start.elapsed().as_millis()
            );
        }));
        if result.is_err() {
            failures += 1;
            eprintln!("FAIL kind={kind:?} route={route_name}");
        }
    }
    if failures > 0 {
        panic!("{failures} mobile traversal case(s) failed");
    }
}
