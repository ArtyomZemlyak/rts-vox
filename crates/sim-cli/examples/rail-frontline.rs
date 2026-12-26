//! A ready-to-inspect train, open cut and depot order on the authored front.
//! Build with the same model catalogue as the client (normally --features foundry).
//! The three cars are initial scenario stock. The depot order uses the real
//! player command, and must stay queued while the three-lane bay is occupied.
#[path = "../src/fixture.rs"]
mod fixture;

use fx::Fx;
use modding::range::{RangeLayout, RangeUnitKind as Kind};
use sim_core::blast::{
    battle::commands::{Command, Outcome},
    economy::mining_region::{DeliveryTarget, MiningMode},
    BlastRange,
};

fn main() {
    let path = fixture::path("out/rail-frontline/fixture.bin");
    let layout = RangeLayout::from_ron(include_str!("../../../data/range-rail-frontline.ron"))
        .expect("rail frontline");
    let mut r = BlastRange::with_layout(fixture::config(), layout).expect("playable front");
    r.set_physics_workers(1);
    r.set_navigation_workers(1);
    r.start_battle().expect("two sides");
    let id = |kind| {
        r.units
            .iter()
            .position(|u| u.kind == kind)
            .expect("scenario unit")
    };
    let depot = id(Kind::RailDepot);
    let turret = id(Kind::TurretT1);
    assert_eq!(r.rail_depot_options(depot).unwrap().0, 3);

    let train = r
        .spawn_rail_train_at(
            true,
            3,
            0,
            Fx::from_int(550),
            1,
            &[
                (Kind::RailLoco, 1, 2),
                (Kind::RailWagon, 1, 2),
                (Kind::RailDeck, 3, 3),
            ],
        )
        .expect("unoccupied main track");
    let deck = r.rails.as_ref().unwrap().trains[usize::from(train)]
        .as_ref()
        .unwrap()
        .cars[2]
        .unit_id;
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck,
            building: turret,
            offset: [0; 3],
            yaw: 0,
        }),
        Outcome::Applied
    );
    let (min, max) = ([736, 176], [944, 368]);
    let survey = r.survey_geology(min, max, 1);
    assert!(survey.strata_iu[2] > 0, "the quarry must expose ferrite");
    assert_eq!(
        r.execute_command(Command::CreateMiningRegion {
            min,
            max,
            mode: MiningMode::Quarry,
            delivery: DeliveryTarget::Auto,
        }),
        Outcome::Applied
    );
    let (price, ticks, _) = r.rail_car_quote(depot, Kind::RailDeck, 2, 3).unwrap();
    assert_eq!(
        r.execute_command(Command::QueueRailCar {
            depot,
            kind: Kind::RailDeck,
            lanes_w: 2,
            len_slots: 3,
            train: None,
        }),
        Outcome::Queued
    );
    assert_eq!(r.production_progress(depot), Some((0, ticks, 0, price)));
    let mut copy = fixture::save(&path, &r);
    copy.set_navigation_workers(1);
    copy.set_physics_workers(1);
    assert_eq!(copy.mining_regions(), r.mining_regions());
    assert_eq!(copy.survey_geology(min, max, 1), survey);
    assert_eq!(copy.consist_of(deck), Some(train));
    assert!(copy.is_mounted_on_rail(turret));
    assert_eq!(
        copy.production_progress(depot),
        r.production_progress(depot)
    );
    // Advance both copies through the first order update, not just serialization.
    for _ in 0..3 {
        r.step();
        copy.step();
        assert_eq!(copy.state_hash(), r.state_hash());
        assert_eq!(
            copy.production_progress(depot),
            r.production_progress(depot)
        );
    }
    assert_eq!(copy.production_progress(depot), Some((3, ticks, 0, price)));
    println!("Saved {path} with train {train}, deck {deck}, turret {turret}, {} IU ferrite, {price} IU awaiting delivery", survey.strata_iu[2]);
}
