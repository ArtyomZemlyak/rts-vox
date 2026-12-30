//! One ordinary production order financed by the last physical ferrite cell.
//! Optional argument: a new save path for the native client at tick 0.
#[path = "../src/fixture.rs"]
mod fixture;

use modding::range::{RangeEditor, RangeLayout, RangeUnitKind};
use sim_core::blast::{battle::commands::Command, BlastRange, FLOOR};
use std::{env, fs::File, io::Write};

const KIL: usize = 0;
const FERRITE: u64 = 420;
const PIPE: u64 = 400 * 500;
const TANK: u64 = 3384 * 8 * 778;
const INITIAL: u64 = PIPE + TANK - FERRITE;

fn main() {
    assert!(cfg!(feature = "foundry"), "use --features foundry");
    let layout = RangeLayout::from_ron(include_str!("../../../data/range-mycelium-factory.ron"))
        .expect("factory scene");
    let editor = RangeEditor::from_ron(include_str!("../../../data/range-editor.ron")).unwrap();
    let level = layout.ground_level.max(FLOOR + editor.subsoil_units);
    let map = layout.with_ground_level(level).expect("client ground level");
    sim_core::blast::placement::Validator::default()
        .validate(&map)
        .expect("spawn and support");
    assert!(map.colony.expect("factory survey").surveyed);
    let ore_y = u32::try_from(map.colony.unwrap().root[1] - 1).unwrap();
    let mut r = BlastRange::with_layout(fixture::config(), map).unwrap();
    assert!(r.set_physics_workers(1) && r.set_navigation_workers(1));
    r.start_battle().unwrap();

    assert_eq!(r.units.len(), 3);
    assert_eq!(r.world.material(228, ore_y, 330), 17);
    assert_eq!(r.side_store(true).unwrap().0, INITIAL);
    assert_eq!(r.factory_supply_quote(KIL), Some((1, 400, PIPE)));
    assert_eq!(r.production_quote(KIL, RangeUnitKind::Tank), Some((TANK, 140, 200)));
    assert_eq!(r.production_progress(KIL), None);
    let order = Command::Produce { actor: KIL, kind: RangeUnitKind::Tank };
    assert!(r.execute_battle_command(order).accepted());
    assert_eq!(r.production_progress(KIL), Some((0, 140, 0, TANK)));
    println!("ORDER tick={} stock={INITIAL} pipe={PIPE} tank={TANK} short={FERRITE}", r.tick);
    if let Some(path) = env::args_os().nth(1) {
        File::create_new(path).expect("new save path")
            .write_all(&r.snapshot()).expect("write ordered game");
    }

    let mut stalled = None;
    let mut delivered = None;
    for _ in 0..260 {
        r.step();
        let tick = r.tick;
        let v = r.colony_view().expect("active colony");
        let cargo: u64 = v.cargo.iter().map(|&(_, mat, amount)| {
            assert_eq!(mat, 17);
            amount
        }).sum();
        assert!(v.nodes.iter().all(|n| !n.scout));
        assert!(v.mined == 0 || v.mined == FERRITE);
        assert_eq!(v.mined, cargo + v.delivered, "tick {tick}");
        let stock = r.side_store(true).unwrap().0;
        let pipe = if r.factory_supply_connected(KIL) { PIPE } else { 0 };
        let blank = r.production_paid(KIL).unwrap_or(0);
        let exit = r.production_exit(KIL);
        let body = exit.map_or(0, |(id, _)| {
            r.matter.economy.ledger.held(r.matter.body_container(id))
        });
        assert!(fixture::balanced(&r), "ledger at tick {tick}");
        assert!(r.battle.actors.iter().all(|a| a.fired == 0));
        assert_eq!(stock + pipe + blank + body, INITIAL + v.delivered, "tick {tick}");

        if v.delivered == 0 {
            assert!(exit.is_none() && r.units.len() == 3);
            if stock == 0 && stalled.is_none() {
                assert_eq!(pipe, PIPE);
                assert_eq!(cargo, FERRITE);
                assert_eq!(r.world.material(228, ore_y, 330), 0);
                assert_eq!(r.production_progress(KIL), Some((139, 140, TANK - FERRITE, TANK)));
                stalled = Some(tick);
                println!("WAIT tick={tick} stock=0 blank={blank} cargo={cargo} delivered=0");
            }
            continue;
        }
        assert!(stalled.expect("order must run short before delivery") < tick);
        assert_eq!(v.delivered, FERRITE);
        if delivered.is_none() {
            delivered = Some(tick);
            println!("CREDIT tick={tick} delivered={} stock={stock}", v.delivered);
        }
        if let Some((id, _)) = exit {
            assert_eq!((r.units.len(), id), (4, 3));
            assert_eq!(r.units[id].kind, RangeUnitKind::Tank);
            assert!(r.allied(id) && r.units[id].status.alive);
            assert_eq!(r.production_progress(KIL), None);
            assert_eq!((stock, pipe, blank, body), (0, PIPE, 0, TANK));
            println!("LAUNCH tick={tick} unit={id} body={body} stock=0 pipe={pipe}");
            return;
        }
    }
    panic!("factory did not deploy within 260 ticks: {:?}", r.production_progress(KIL));
}
