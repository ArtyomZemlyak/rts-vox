use super::*;
use modding::explosion::ExplosionConfig;
use modding::range::{RangeBlock, RangeLayout, RangeUnitDef};
use modding::range_colony::Attack;
use modding::range_frontier::Contest;

fn campaign(local: bool) -> BlastRange {
    let mut map = RangeLayout::from_ron(include_str!("../../../data/fixture-drive.ron")).unwrap();
    map.ground_level = 16;
    map.blocks = vec![
        RangeBlock {
            min: [0; 3],
            max: [768, 128, 768],
            material: 0,
        },
        RangeBlock {
            min: [0; 3],
            max: [768, 16, 768],
            material: 1,
        },
    ];
    let unit = |kind, allied, at| RangeUnitDef {
        kind,
        allied,
        at,
        weapon: None,
    };
    map.units = vec![
        unit(RangeUnitKind::Base, true, [172, 16, 384]),
        unit(RangeUnitKind::Commander, false, [602, 16, 224]),
        unit(RangeUnitKind::Base, false, [602, 16, 548]),
    ];
    map.colony = Some(Seed {
        root: [320, 16, 384],
        reach: 192,
        allied: true,
        surveyed: false,
        max_nodes: 512,
        search_budget: 128,
        growth_budget: 18,
        packet_limit: 8,
        hops_per_tick: 4,
        reinforcement: 8,
        decay: 1,
        attack: Attack::Off,
        step_ticks: 3,
        seize_ticks: 36,
        growth: None,
    });
    let rules = Contest {
        player: if local {
            Faction::Mycelium
        } else {
            Faction::Cybers
        },
        rival: if local {
            Faction::Cybers
        } else {
            Faction::Mycelium
        },
        ..Contest::stock()
    };
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut game = BlastRange::with_layout(cfg, rules.deploy(map).unwrap()).unwrap();
    game.set_physics_workers(1);
    game.set_navigation_workers(1);
    game.start_battle().unwrap();
    game
}

#[test]
fn colony_guide_order_survives_restore_and_cancels_without_stopping_the_colony() {
    let mut game = campaign(true);
    let p = [460, 384];
    assert!(game.local_colony_base(0));
    assert!(!game.local_colony_base(2));
    assert!(!game.battle_order(2, Order::Rally(p), None));
    assert!(!game.battle_order(0, Order::Rally([600, 384]), None));
    assert!(game.battle_order(0, Order::Rally(p), None));
    for _ in 0..8 {
        game.step();
    }
    assert_eq!(game.local_colony_marker(0), Some(p));
    let image = game.snapshot();
    let mut replay = BlastRange::restore_serial(game.config, &image).unwrap();
    assert_eq!(game.state_hash(), replay.state_hash());
    assert_eq!(replay.local_colony_marker(0), Some(p));
    assert_eq!(
        game.build_replica().unwrap().local_colony_marker(0),
        Some(p)
    );
    for _ in 0..4 {
        game.step();
        replay.step();
    }
    assert_eq!(game.state_hash(), replay.state_hash());
    assert!(game.matter.economy.ledger.balanced());
    assert!(game.battle_order(0, Order::Hold, None));
    assert_eq!(game.local_colony_marker(0), None);
    let before = game.colony_view().unwrap().nodes.len();
    game.step();
    assert!(game.colony_view().unwrap().nodes.len() > before);
    // A forged marker is invalid on the rival's Base or outside the disc.
    game.battle.actors[2].order = Order::Rally(p);
    assert!(BlastRange::restore_serial(game.config, &game.snapshot()).is_none());
    game.battle.actors[2].order = Order::Hold;
    game.battle.actors[0].order = Order::Rally([600, 384]);
    assert!(BlastRange::restore_serial(game.config, &game.snapshot()).is_none());
}

#[test]
fn colony_guide_hidden_on_opposite_seat_and_cannot_regrow_a_destroyed_root() {
    let mut game = campaign(false);
    let p = [460, 384];
    assert!(!game.local_colony_base(0));
    assert!(!game.local_colony_base(2));
    assert!(!game.battle_order(0, Order::Rally(p), None));
    assert!(!game.battle_order(2, Order::Rally(p), None));
    game.battle.actors[0].order = Order::Rally(p);
    assert!(game.valid_colony_orders());
    assert_eq!(game.local_colony_marker(0), None);
    let mut ours = campaign(true);
    assert!(ours.battle_order(0, Order::Rally(p), None));
    let root = ours.colony_view().unwrap().root;
    ours.colony_hit(root);
    assert!(ours.local_colony_root_lost());
    assert!(!ours.battle_order(0, Order::Rally([400, 380]), None));
    ours.step();
    assert!(ours.local_colony_root_lost());
    assert!(ours.build_replica().unwrap().local_colony_root_lost());
    assert_eq!(ours.frontier().unwrap().1.player.ore, 0);
}
