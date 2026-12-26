//! A ready-to-inspect train, open cut and depot order on the authored front.
//! Build with the same model catalogue as the client (normally --features foundry).
//! Use the same two trains and two mounts as the playable map. Exercise
//! a player order and compare the amount deposited before and after reload.
#[path = "../src/fixture.rs"]
mod fixture;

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

    let train = 0u16;
    let net = r.rails.as_ref().unwrap();
    assert_eq!(net.trains.iter().flatten().count(), 2);
    let front = net.trains[usize::from(train)].as_ref().unwrap();
    let deck = front.cars[1].unit_id;
    assert_eq!(r.units[deck].kind, Kind::RailDeck);
    assert_eq!(front.cars[1].mounted.len(), 2);
    assert!(r.is_mounted_on_rail(turret));
    assert!(r.is_mounted_on_rail(id(Kind::ArtilleryTurretT2)));
    let (min, max) = ([756, 345], [951, 466]);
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
    let paid = (u128::from(price) * 3).div_ceil(u128::from(ticks)) as u64;
    assert!(paid > 0 && paid < price);
    assert_eq!(copy.production_progress(depot), Some((3, ticks, paid, price)));
    let restored = r.fork_for_worker().expect("restore the partly paid order");
    assert_eq!(restored.production_progress(depot), r.production_progress(depot));
    assert_eq!(restored.state_hash(), r.state_hash());
    println!("Saved {path} with train {train}, deck {deck}, turret {turret}, {} IU ferrite, order {price} IU, {paid} IU paid after three ticks", survey.strata_iu[2]);
}
