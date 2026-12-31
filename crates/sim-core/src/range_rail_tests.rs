//! Comprehensive headless tests for modular multi-lane railways, moving
//! mounted buildings, one-way mobile shields, native tunnels/trenches,
//! level crossings, consist-mass ramming, `Ledger` conservation, and
//! bit-exact snapshot/restore + multi-worker determinism.

use super::{
    battle::commands::{Command, Outcome},
    rail::{DepotWait, LoaderMode, SectionKind, TrainState},
    BlastRange,
};
use fx::Fx;
use modding::{
    explosion::ExplosionConfig,
    range::{RangeBlock, RangeLayout, RangeUnitDef, RangeUnitKind},
};

pub(super) fn flat_rail_range(size: [u32; 3], extra_blocks: Vec<RangeBlock>, extra_units: Vec<RangeUnitDef>) -> BlastRange {
    let size = [size[0].max(128), size[1].max(128), size[2].max(128)];
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    layout.size = size;
    layout.ground_level = 16;
    layout.clear_min = [16, 16];
    layout.clear_max = [size[0] as i32 - 16, size[2] as i32 - 16];
    layout.blocks = extra_blocks;
    layout.shields.clear();
    layout.course = None;
    layout.battle = true;
    layout.endless_battle = true;
    layout.units = vec![
        RangeUnitDef {
            kind: RangeUnitKind::Base,
            allied: true,
            at: [100, 16, 100],
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::Base,
            allied: false,
            at: [size[0] as i32 - 100, 16, size[2] as i32 - 100],
            weapon: None,
        },
    ];
    layout.units.extend(extra_units);
    let mut econ = modding::range_economy::RangeEconomy::stock();
    if let Some(b) = econ.balance.as_mut() {
        b.ai = None;
    }
    layout.economy = Some(econ);
    let mut r = BlastRange::with_layout(cfg, layout).unwrap();
    r.start_battle().unwrap();
    r
}

#[test]
fn rail_sandbox_snaps_the_same_car_on_replica_and_worker_without_orphans() {
    let mut r = flat_rail_range([1024, 128, 768], vec![], vec![]);
    let kind = RangeUnitKind::RailLoco;
    let point = [446, 16, 402];
    let before = r.state_hash();
    assert!(r.place_sandbox_unit(kind, true, point, 0).is_err());
    assert_eq!(r.state_hash(), before);
    let edge = r.add_prebuilt_rail_for_test(&[[100, 16, 400], [920, 16, 400]], 1, true).unwrap();
    let pose = r.sandbox_rail_pose(kind, true, point, 0).unwrap();
    let reverse = r.sandbox_rail_pose(kind, true, point, 1).unwrap();
    assert_eq!(pose.0, reverse.0);
    assert_ne!(pose.1, reverse.1);
    let uid = r.units.len();
    let mut frame = super::published_frame::PublishedSimFrame::new();
    r.export_published_frame(&mut frame);
    let mut replica = r.fork_for_worker().unwrap();
    replica.set_replica_mode(true);
    replica.enable_client_outbox(true);
    replica.apply_published_frame(&mut frame);
    assert!(replica.rails.is_none());
    assert_eq!(replica.sandbox_rail_pose(kind, true, point, 0), Ok(pose));
    let place = |allied, at| Command::PlaceSandboxUnit { kind, allied, at, yaw: 0 };
    let before = r.state_hash();
    for bad in [place(false, point), place(true, [446, 16, 150]), place(true, [i32::MIN, 0, 0])] {
        assert_eq!(replica.execute_command(bad), Outcome::Rejected);
        assert_eq!(r.execute_command(bad), Outcome::Rejected);
    }
    assert_eq!(r.state_hash(), before);
    assert!(replica.take_client_outbox().is_empty());
    let store = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    let balance = r.matter.economy.ledger.held(store);
    assert_eq!(replica.execute_command(place(true, point)), Outcome::Applied);
    assert_eq!(replica.execute_command(place(true, point)), Outcome::Rejected);
    let ingress = replica.take_client_outbox();
    assert_eq!(ingress.len(), 1);
    // The worker had already published this frame before draining input.
    r.export_published_frame(&mut frame);
    replica.apply_published_frame(&mut frame);
    assert_eq!(replica.rail_placement_failure(), None);
    assert_eq!(replica.battle.pending_rail_sites.len(), 1, "unrelated rejections cannot confirm a placement");
    assert_eq!(replica.execute_command(place(true, [630, 16, 400])), Outcome::Rejected);
    assert!(replica.take_client_outbox().is_empty());
    assert_eq!(replica.units.len(), uid);
    assert_eq!(r.execute_command(ingress[0]), Outcome::Applied);
    assert_eq!(r.units.len(), uid + 1);
    assert_eq!(r.matter.economy.ledger.held(store), balance);
    let train = r.consist_of(uid).expect("the car belongs to a moving consist");
    assert_eq!(r.units[uid].motion.pos, pose.0);
    assert_eq!(r.units[uid].motion.drive.head, pose.1);
    r.export_published_frame(&mut frame);
    replica.apply_published_frame(&mut frame);
    assert_eq!(replica.consist_of(uid), Some(train));
    assert!(replica.battle.pending_rail_sites.is_empty());
    let busy = r.state_hash();
    assert_eq!(replica.execute_command(place(true, point)), Outcome::Rejected);
    assert!(replica.take_client_outbox().is_empty());
    assert_eq!(r.execute_command(place(true, point)), Outcome::Rejected);
    assert_eq!(r.state_hash(), busy);
    let mut restored = BlastRange::restore(r.config.clone(), &r.snapshot()).expect("placed locomotive");
    assert_eq!(restored.state_hash(), busy);
    let send = Command::DispatchTrain { train, target_edge: edge, target_s: 650 };
    for world in [&mut r, &mut restored] {
        assert_eq!(world.execute_command(send), Outcome::Applied);
        for _ in 0..40 {
            world.step_rails(&mut [], &mut Vec::new());
        }
        assert!(world.units[uid].motion.pos[0] > pose.0[0]);
    }
    assert_eq!(r.state_hash(), restored.state_hash());
}

#[test]
fn rail_sandbox_registers_portals_added_after_track_and_keeps_inventory() {
    let mut r = flat_rail_range([1024, 128, 768], vec![], vec![]);
    let edge = r.add_prebuilt_rail_for_test(&[[120, 16, 400], [900, 16, 400]], 2, true).unwrap();
    let depot = r.place_sandbox_unit(RangeUnitKind::RailDepot, true, [300, 16, 400], 0).unwrap();
    let loader = r.place_sandbox_unit(RangeUnitKind::RailLoader, true, [662, 16, 400], 0).unwrap();
    let assert_bays = |world: &BlastRange| {
        let net = world.rails.as_ref().unwrap();
        assert_eq!((net.depots.len(), net.loaders.len()), (1, 1));
        assert_eq!((net.depots[0].unit_id, net.depots[0].edge), (depot, edge));
        assert_eq!((net.loaders[0].unit_id, net.loaders[0].edge), (loader, edge));
    };
    assert_bays(&r);
    let before = r.state_hash();
    assert!(r.try_register_rail_structure(depot) && r.try_register_rail_structure(loader));
    assert_eq!(r.state_hash(), before);
    let restored = BlastRange::restore(r.config.clone(), &r.snapshot()).unwrap();
    assert_bays(&restored);
    assert_eq!(restored.state_hash(), before);
}

#[test]
fn rail_sandbox_keeps_pending_track_empty_and_places_both_lanes_in_order() {
    let mut r = flat_rail_range([1024, 128, 768], vec![], vec![]);
    let kind = RangeUnitKind::RailWagon;
    assert_eq!(r.execute_command(Command::BuildRail {
        waypoints: [[130, 16, 272], [888, 16, 272], [0; 3]],
        count: 2, lanes: 1, allied: true, prebuilt: false,
    }), Outcome::Applied);
    let uid = r.units.len();
    assert!(r.place_sandbox_unit(kind, true, [400, 16, 272], 0).is_err());
    assert_eq!(r.units.len(), uid);
    r.add_prebuilt_rail_for_test(&[[120, 16, 524], [900, 16, 524]], 2, true).unwrap();
    let mut centres = Vec::new();
    for yaw in [0, 1] {
        let p = [480, 16, 524];
        let pose = r.sandbox_rail_pose(kind, true, p, yaw).unwrap();
        let id = r.place_sandbox_unit(kind, true, p, yaw).unwrap();
        assert!(r.is_rail_bound(id));
        assert_eq!(r.units[id].motion.pos, pose.0);
        centres.push(pose.0[2]);
    }
    assert_ne!(centres[0], centres[1]);
    assert!(r.place_sandbox_unit(kind, true, [480, 16, 524], 0).is_err());
    assert_eq!(r.units.len(), uid + 2);
}

#[test]
fn rail_sandbox_respects_clicked_lane_and_orientation_on_the_diagonal() {
    let mut r = flat_rail_range([1408, 160, 1408], vec![], vec![]);
    let edge = r.add_prebuilt_rail_for_test(
        &[[292, 16, 292], [1028, 16, 1028]], 4, true,
    ).unwrap();
    // The cursor is above lane 3. Lane 0 is also free, 120 cells away.
    let unit = RangeUnitKind::RailWagon;
    let cs = r.rails.as_ref().unwrap().sample_edge_center(edge, Fx::from_int(480)).unwrap();
    let pitch = Fx::from_int(r.rail_tuning().lane_pitch_cells);
    let p = |lane| {
        let lat = fx::rail::lane_center_offset(4, 1, lane, pitch);
        std::array::from_fn(|i| cs.pos[i].add(cs.right[i].mul(lat)).to_int_trunc())
    };
    for lane in [3, 2] {
        let (ghost, picked) = r.sandbox_rail_preview(unit, true, p(lane), 0).unwrap();
        assert_eq!(picked, lane);
        let id = r.place_sandbox_unit(unit, true, p(lane), 0).unwrap();
        assert_eq!(r.units[id].motion.pos, ghost.pos);
        let (red, reason) = r.sandbox_car_hint(unit, true, p(lane), 0);
        assert_eq!(red, Some((ghost, lane)));
        assert!(reason.is_some());
        assert!(r.place_sandbox_unit(unit, true, p(lane), 1).is_err(),
            "a reserved lane cannot redirect the order to its free neighbour");
        let t = r.consist_of(id).unwrap() as usize;
        assert_eq!(r.rails.as_ref().unwrap().trains[t].as_ref().unwrap().lane_offset, lane);
    }
    let before = r.state_hash();
    assert!(r.place_sandbox_unit(unit, true, p(3), 0).is_err(), "do not shift two lanes away");
    let mut below = p(0);
    below[1] += 64;
    assert!(r.place_sandbox_unit(unit, true, below, 0).is_err(), "wrong deck");
    assert_eq!(r.state_hash(), before);
}

#[test]
fn rail_sandbox_outer_lane_wins_over_a_nearer_track_axis_even_when_busy() {
    let mut r = flat_rail_range([800, 128, 1344], vec![], vec![]);
    let pitch = r.rail_tuning().lane_pitch_cells;
    let kind = RangeUnitKind::RailWagon;
    let mut cases = Vec::new();
    for (z, width) in [(240, 2u8), (448, 3), (688, 4), (1040, 8)] {
        let border = z + i32::from(width) * pitch / 2;
        let neighbour = border + pitch / 2;
        let track = |at| [[156, 16, at], [644, 16, at]];
        let wide = r.add_prebuilt_rail_for_test(&track(z), width, true).unwrap();
        r.add_prebuilt_rail_for_test(&track(neighbour), 1, true).unwrap();
        cases.push((wide, width, border, neighbour));
    }
    let mut copy = r.fork_for_worker().unwrap();
    copy.set_replica_mode(true);
    copy.enable_client_outbox(true);
    let mut frame = super::published_frame::PublishedSimFrame::new();
    r.export_published_frame(&mut frame);
    copy.apply_published_frame(&mut frame);
    for (wide, width, border, neighbour) in cases {
        let at = [400, 16, border - 9];
        let preview = |sim: &BlastRange, p| sim.sandbox_rail_preview(kind, true, p, 0);
        let (pose, lane) = preview(&r, at).unwrap();
        assert_eq!(lane, width - 1);
        assert_eq!(pose.pos[2], Fx::from_int(border - pitch / 2));
        assert_eq!(preview(&copy, at), Ok((pose, lane)));
        let order = Command::PlaceSandboxUnit { kind, allied: true, at, yaw: 0 };
        assert_eq!(copy.execute_command(order), Outcome::Applied);
        assert_eq!(copy.execute_command(order), Outcome::Rejected);
        let ingress = copy.take_client_outbox();
        assert_eq!(ingress.len(), 1);
        let uid = r.units.len();
        assert_eq!(r.execute_command(ingress[0]), Outcome::Applied);
        let train = r.consist_of(uid).unwrap() as usize;
        assert_eq!(r.rails.as_ref().unwrap().trains[train].as_ref().unwrap().edge, wide);
        r.export_published_frame(&mut frame);
        copy.apply_published_frame(&mut frame);
        assert!(copy.battle.pending_rail_sites.is_empty());
        for sim in [&r, &copy] {
            assert!(preview(sim, at).is_err());
            let (next, lane) = preview(sim, [400, 16, border + 9]).unwrap();
            assert_eq!((next.pos[2], lane), (Fx::from_int(neighbour), 0));
        }
    }
}

#[test]
fn rail_sandbox_diagonal_portals_block_the_same_lanes_before_and_after_publication() {
    let mut r = flat_rail_range([1248, 160, 1248], vec![], vec![]);
    r.add_prebuilt_rail_for_test(&[[240, 16, 240], [992, 16, 992]], 6, true).unwrap();
    let mut copy = r.fork_for_worker().unwrap();
    copy.set_replica_mode(true);
    copy.enable_client_outbox(true);
    let mut frame = super::published_frame::PublishedSimFrame::new();
    r.export_published_frame(&mut frame);
    copy.apply_published_frame(&mut frame);
    // At 45 degrees the aligned world box covers a free lane on both sides.
    for (kind, mid, shift, lane) in [
        (RangeUnitKind::RailLoader, 428, 42, 4),
        (RangeUnitKind::RailDepot, 808, 71, 5),
    ] {
        let at = [mid, 16, mid];
        let car = |sim: &BlastRange, d| {
            sim.sandbox_rail_preview(RangeUnitKind::RailWagon, true, [mid-d, 16, mid+d], 0)
        };
        let outside = car(&r, shift).unwrap();
        assert_eq!(outside.1, lane);
        assert!(car(&r, 14).is_ok());
        let check = |sim: &BlastRange| {
            assert_eq!(car(sim, shift), Ok(outside));
            assert!(car(sim, 14).is_err());
        };
        let order = Command::PlaceSandboxUnit { kind, allied: true, at, yaw: 0 };
        assert_eq!(copy.execute_command(order), Outcome::Applied);
        check(&copy);
        let ingress = copy.take_client_outbox();
        assert_eq!(ingress.len(), 1);
        assert_eq!(r.execute_command(ingress[0]), Outcome::Applied);
        check(&r);
        r.export_published_frame(&mut frame);
        copy.apply_published_frame(&mut frame);
        assert!(copy.battle.pending_rail_sites.is_empty());
        check(&copy);
    }
}

#[test]
fn rail_sandbox_replica_does_not_allocate_a_portal_before_placement() {
    let mut r = flat_rail_range([1024, 128, 768], vec![], vec![]);
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [908, 16, 400]], 2, true).unwrap();
    let mut copy = r.fork_for_worker().unwrap();
    copy.set_replica_mode(true);
    copy.enable_client_outbox(true);
    let mut frame = super::published_frame::PublishedSimFrame::new();
    r.export_published_frame(&mut frame);
    copy.apply_published_frame(&mut frame);
    let before = copy.units.len();
    let station = |kind, at| Command::PlaceSandboxUnit { kind, allied: true, at, yaw: 0 };
    assert_eq!(copy.execute_command(station(RangeUnitKind::RailDepot, [100,16,100])), Outcome::Rejected);
    assert!(copy.take_client_outbox().is_empty());
    for (kind, x) in [(RangeUnitKind::RailLoader, 310), (RangeUnitKind::RailDepot, 676)] {
        let heading = copy.sandbox_portal_heading(kind, true, [x,16,400]).unwrap();
        assert_eq!(r.sandbox_portal_heading(kind, true, [x,16,400]), Some(heading));
        assert_eq!(copy.sandbox_portal_heading(kind, false, [x,16,400]), None);
        assert_eq!(copy.execute_command(station(kind, [x,16,400])), Outcome::Applied);
        assert!(copy.sandbox_portal_preview(kind, true, [x,16,400], 0).is_err());
        assert_eq!(copy.execute_command(station(kind, [x,16,400])), Outcome::Rejected);
        assert_eq!(copy.units.len(), before);
        let commands = copy.take_client_outbox();
        assert_eq!(commands.len(), 1);
        assert_eq!(r.execute_command(commands[0]), Outcome::Applied);
        assert_eq!(r.units.last().unwrap().motion.drive.head, heading);
    }
    r.export_published_frame(&mut frame);
    copy.apply_published_frame(&mut frame);
    assert_eq!(copy.units.len(), before+2);
    let rail = copy.published_rail.as_ref().unwrap();
    assert_eq!(rail.loaders[0].unit_id, before);
    assert_eq!(rail.depots[0].unit_id, before+1);
    assert_eq!(copy.rail_depot_options(before + 1), r.rail_depot_options(before + 1));
}

#[test]
fn rail_sandbox_replica_releases_rejected_orders_without_discarding_later_clicks() {
    let mut r = flat_rail_range([1024, 128, 768], vec![], vec![]);
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [908, 16, 400]], 1, true).unwrap();
    let mut copy = r.fork_for_worker().unwrap();
    copy.set_replica_mode(true);
    copy.enable_client_outbox(true);
    let mut frame = super::published_frame::PublishedSimFrame::new();
    r.export_published_frame(&mut frame);
    copy.apply_published_frame(&mut frame);
    let order = |kind, x| Command::PlaceSandboxUnit { kind, allied: true, at: [x,16,400], yaw: 0 };
    let car = order(RangeUnitKind::RailWagon, 300);
    let portal = order(RangeUnitKind::RailDepot, 696);
    let initial = r.units.len();
    assert_eq!(copy.execute_command(car), Outcome::Applied);
    assert_eq!(copy.execute_command(order(RangeUnitKind::RailLoader, 300)), Outcome::Rejected);
    assert_eq!(copy.execute_command(portal), Outcome::Applied);
    let ingress = copy.take_client_outbox();
    assert_eq!(ingress.len(), 2);
    assert_eq!(copy.units.len(), initial);
    // A blocker arrives on the authoritative side after the preview.
    r.place_sandbox_unit(RangeUnitKind::RailLoader, true, [300,16,400], 0).unwrap();
    let before = r.state_hash();
    assert_eq!(r.execute_command(ingress[0]), Outcome::Rejected);
    assert_eq!(r.state_hash(), before);
    r.export_published_frame(&mut frame);
    copy.apply_published_frame(&mut frame);
    assert_eq!(copy.battle.pending_rail_sites.len(), 1);
    let failure = copy.rail_placement_failure().expect("worker rejection shown");
    assert_eq!(failure.1, RangeUnitKind::RailWagon);
    assert!(!failure.2.is_empty());
    assert_eq!(copy.execute_command(portal), Outcome::Rejected);
    assert_eq!(r.execute_command(ingress[1]), Outcome::Applied);
    r.export_published_frame(&mut frame);
    copy.apply_published_frame(&mut frame);
    assert!(copy.battle.pending_rail_sites.is_empty());
    assert_eq!(copy.rail_placement_failure(), Some(failure));
    assert_eq!(copy.units.len(), initial + 2);
    assert_eq!(copy.published_rail.as_ref().unwrap().depots[0].unit_id, initial + 1);
}

#[test]
fn rail_preview_marker_uses_the_failing_lane_and_keeps_the_curve_on_grade_rejection() {
    use super::rail::{RailPlanIssue, TrackFault};
    // The centre stays clear, but one of three lanes meets a rock face.
    let wall = RangeBlock {
        min: [260, 16, 290],
        max: [382, 64, 304],
        material: 6,
    };
    let mut r = flat_rail_range([608, 128, 512], vec![wall], vec![]);
    let segment = [[100, 16, 256], [500, 16, 256]];
    let clear = r.rail_preview(&segment, 1);
    assert_eq!((clear.issue, clear.issue_at), (None, None));
    let blocked = r.rail_preview(&segment, 3);
    assert_eq!(blocked.issue, Some(RailPlanIssue::Headroom));
    let [x, y, z] = blocked.issue_at.expect("the occupied column");
    assert_eq!(z, 296);
    assert!(r.world.solid(x as u32, y as u32, z as u32));
    let steep = [[100, 16, 256], [336, 88, 256]];
    let bad = r.rail_preview(&steep, 1);
    assert_eq!(bad.issue, Some(RailPlanIssue::Geometry(TrackFault::Grade)));
    let limit = Fx::from_ratio(r.rail_tuning().max_grade_permille as i32, 1000);
    let first = bad
        .samples
        .iter()
        .find(|s| s.tangent[1].abs() > limit)
        .unwrap();
    assert_eq!(bad.issue_at, Some(first.pos.map(Fx::to_int_trunc)));
    for (points, lanes) in [(segment, 3), (steep, 1)] {
        assert!(!r
            .execute_command(Command::BuildRail {
                waypoints: [points[0], points[1], [0; 3]],
                count: 2,
                lanes,
                allied: true,
                prebuilt: false,
            })
            .accepted());
        assert!(r.rails.is_none());
    }
    let arc = [[100, 16, 256], [128, 16, 256], [128, 16, 400]];
    let rejected = r.rail_preview(&arc, 1);
    assert_eq!(
        rejected.issue,
        Some(RailPlanIssue::Geometry(TrackFault::Radius))
    );
    assert_eq!(rejected.issue_at, Some(arc[1]));
}

#[test]
fn rail_low_fall_rechecks_far_end_and_reopens_below_a_roof() {
    use super::rail::SectionState;
    let mut r = flat_rail_range([576, 128, 480], vec![], vec![]);
    r.add_prebuilt_rail_for_test(&[[100, 16, 256], [420, 16, 256]], 1, true)
        .unwrap();
    let state = |r: &BlastRange, i: usize| {
        r.rails.as_ref().unwrap().sections[i].as_ref().unwrap().state
    };
    let mut changed = nav::vehicle::Changed::default();
    // Only the last 5.6 m of the 16 m section, far from the index corner.
    changed.columns((200..256).flat_map(|x| (246..=266).map(move |z| [x, z])));
    let layer = |r: &mut BlastRange, y: u32, add: bool| {
        for x in 200..256 {
            for z in 246..=266 {
                if add {
                    r.world.queue_edit(voxel::Edit::put(x, y, z, 6));
                } else {
                    r.world.queue_dig(x, y, z);
                }
            }
        }
        while r.world.has_pending_edits() {
            r.world.flush();
        }
        r.invalidate_rail_from_changes(&changed);
    };
    layer(&mut r, 62, true);
    assert_eq!(state(&r, 0), SectionState::Operational);
    // Simulate a slab deposited after the spawning tick. The old isolated
    // probes at +8 and +22 miss an obstacle filling cells +1 through +5.
    for y in 17..=21 {
        layer(&mut r, y, true);
    }
    assert_eq!(state(&r, 0), SectionState::Broken);
    assert_eq!(state(&r, 1), SectionState::Operational);
    for y in (17..=21).rev() {
        layer(&mut r, y, false);
    }
    assert!(r.world.solid(232, 62, 256));
    assert_eq!(state(&r, 0), SectionState::Operational);
}

#[test]
fn depot_progress_uses_scenario_seconds_and_preserves_long_orders_in_frames() {
    use super::rail::{DepotOrder, RailDepotState, RailNetwork};
    use modding::range_economy::{MAX_BUILD_SECS, RangeEconomy};
    let mut custom = RangeEconomy::stock();
    let kind = RangeUnitKind::RailWagon;
    let stock = custom.kind(kind).unwrap().build_secs * crate::TICKS_PER_SECOND as u32;
    assert_eq!(DepotOrder::build_ticks(kind, None), stock);
    custom.kind_mut(kind).unwrap().build_secs = MAX_BUILD_SECS;
    custom.validate().unwrap();
    let ticks = MAX_BUILD_SECS * crate::TICKS_PER_SECOND as u32;
    assert!(ticks > u32::from(u16::MAX));
    let order = DepotOrder {
        kind,
        lanes_w: 1,
        len_slots: 1,
        target_train: None,
        ticks_left: stock / 2,
        total_ticks: 0,
        paid_iu: 0,
        cost_iu: 0,
        escrow: None,
    };
    let elapsed = ticks - order.ticks_left;
    assert!(elapsed > u32::from(u16::MAX));
    assert_eq!(order.progress(Some(&custom)), (elapsed, ticks));
    let mut restricted = custom.clone();
    restricted.production.as_mut().unwrap().producers.iter_mut()
        .find(|p| p.kind == RangeUnitKind::RailDepot).unwrap().produces.retain(|&k| k != kind);
    assert_eq!(DepotOrder::build_ticks(kind, Some(&restricted)), 0);
    let mut net = RailNetwork::new(modding::rail::RailTuning::stock());
    net.depots.push(RailDepotState {
        unit_id: 0,
        edge: 0,
        s: Fx::ZERO,
        lanes: 1,
        allied: true,
        queue: vec![order],
    });
    let ledger = crate::matter::Ledger::new();
    let frame = net.publish_with_economy(&ledger, Some(&custom), None);
    assert_eq!(frame.depots[0].queue, vec![(kind, elapsed, ticks)]);
    assert_eq!(frame.depots[0].available_dm, None);
    assert_eq!(frame.depots[0].wait, None);
    assert_eq!(net.publish(&ledger).depots[0].queue, vec![(kind, stock - stock / 2, stock)]);
}

#[test]
fn depot_exit_checks_one_side_and_keeps_a_blocked_order_until_release() {
    let depot = 2;
    let kind = RangeUnitKind::RailLoco;
    let mut r = flat_rail_range(
        [608, 128, 512],
        vec![],
        vec![RangeUnitDef {
            kind: RangeUnitKind::RailDepot,
            allied: true,
            at: [300, 16, 256],
            weapon: None,
        }],
    );
    r.add_prebuilt_rail_for_test(&[[200, 16, 256], [400, 16, 256]], 1, true).unwrap();
    let net = r.rails.as_mut().unwrap();
    // Pin the exact midpoint independently of the chord lookup table.
    net.depots[0].s = Fx::from_int(100);
    let edge = usize::from(net.depots[0].edge);
    let track_len = net.edges[edge].as_ref().unwrap().total_len;
    assert_eq!(r.rail_depot_room(depot, kind, 2), Some((136, 100)));
    assert_eq!(r.rail_depot_room(depot, RangeUnitKind::Base, 2), None);
    let slot = r.rail_tuning().deck_slot_len_cells;
    assert_eq!(r.rail_depot_room(depot, RangeUnitKind::RailDeck, 255), Some((4 * slot, 100)));
    let store = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    let price = r.rail_car_quote(depot, kind, 1, 2).unwrap().0;
    r.matter.economy.ledger.generate(store, price);
    for car in [kind, RangeUnitKind::RailWagon] {
        assert_eq!(r.execute_command(Command::QueueRailCar {
            depot, kind: car, lanes_w: 1, len_slots: 2, train: None,
        }), Outcome::Queued);
    }
    assert_eq!(r.rail_depot_wait(depot), None);
    r.step_rail_depots();
    let front = &mut r.rails.as_mut().unwrap().depots[0].queue[0];
    assert!(front.paid_iu > 0);
    front.ticks_left = 1;
    let queue = r.rails.as_ref().unwrap().depots[0].queue.clone();
    let balance = r.matter.economy.ledger.held(store);
    let short = Some(DepotWait::ShortTrack { needed_dm: 136, available_dm: 100 });
    assert_eq!(r.rail_depot_wait(depot), short);
    r.step_rail_depots();
    assert_eq!(r.rails.as_ref().unwrap().depots[0].queue, queue);
    assert_eq!(r.matter.economy.ledger.held(store), balance);

    // The renderer would round the bay down and overstate the remaining run.
    let exact = track_len.sub(Fx::from_int(136));
    r.rails.as_mut().unwrap().depots[0].s = exact.add(Fx(1));
    let almost = Some(DepotWait::ShortTrack { needed_dm: 136, available_dm: 135 });
    assert_eq!(r.rail_depot_wait(depot), almost);
    let live = r.rails.take().unwrap();
    r.published_rail = Some(live.publish(&r.matter.economy.ledger));
    assert_eq!(r.rail_depot_room(depot, kind, 2), Some((136, 135)));
    assert_eq!(r.rail_depot_wait(depot), almost);
    r.published_rail = None;
    r.rails = Some(live);

    let net = r.rails.as_mut().unwrap();
    net.depots[0].s = exact;
    assert!(net.edges[edge].as_mut().unwrap().reserve_lanes(7, 0, 1));
    assert_eq!(r.rail_depot_room(depot, kind, 2), Some((136, 136)));
    assert_eq!(r.rail_depot_wait(depot), Some(DepotWait::Occupied));
    r.step_rail_depots();
    let net = r.rails.as_mut().unwrap();
    assert_eq!(net.depots[0].queue, queue);
    net.edges[edge].as_mut().unwrap().release_train(7);
    assert_eq!(r.rail_depot_wait(depot), None);
    r.step_rail_depots();
    let net = r.rails.as_ref().unwrap();
    assert_eq!(net.depots[0].queue, queue[1..]);
    assert_eq!(net.trains.iter().flatten().next().unwrap().dir, -1);
    assert_eq!(r.matter.economy.ledger.held(store), balance - (price - queue[0].paid_iu));
}

#[test]
fn rail_widening_checks_retained_switch_history_before_taking_payment() {
    // All cars fit on the head edge. The entry behind it remains for
    // blending, so a newly widened offset must still be legal there.
    let mut r = flat_rail_range([1024, 128, 512], Vec::new(), Vec::new());
    r.add_prebuilt_rail_for_test(&[[100, 16, 320], [420, 16, 320]], 2, true).unwrap();
    r.add_prebuilt_rail_for_test(&[[420, 16, 320], [900, 16, 320]], 3, true).unwrap();
    let tid = r.spawn_rail_train_at(true, 1, 1, Fx::from_int(310), 1, &[
        (RangeUnitKind::RailLoco, 1, 2),
    ]).unwrap();
    let net = r.rails.as_mut().unwrap();
    let t = net.trains[usize::from(tid)].as_mut().unwrap();
    t.trail.push((0, 1, 1));
    net.edges[0].as_mut().unwrap().lane_reservations[0] = Some(7);
    let trains = net.trains.clone();
    let edges = net.edges.clone();
    assert!(!net.can_couple_car(tid, 3));
    assert!(!net.can_couple_car(tid, 2));
    assert!(net.couple_with(tid, 2, 80, || panic!("charged a blocked switch")).is_err());
    assert_eq!(net.trains, trains);
    assert_eq!(net.edges, edges);
    net.edges[0].as_mut().unwrap().lane_reservations[0] = None;
    assert!(!net.can_couple_car(tid, 3));
    assert!(net.can_couple_car(tid, 2));
    assert_eq!(net.couple_with(tid, 2, 80, || Err("ready to pay")), Err("ready to pay"));
    assert_eq!(net.trains, trains);
}

#[test]
fn rail_widening_a_detached_car_uses_the_free_interval_beside_it() {
    let mut r = flat_rail_range([1024, 96, 1024], Vec::new(), Vec::new());
    r.add_prebuilt_rail_for_test(&[[120, 16, 512], [890, 16, 512]], 2, true).unwrap();
    let lead = r.spawn_rail_train_at(true, 2, 0, Fx::from_int(640), 1, &[
        (RangeUnitKind::RailDeck, 2, 2), (RangeUnitKind::RailWagon, 1, 2),
    ]).unwrap();
    let net = r.rails.as_mut().unwrap();
    let rear = net.uncouple_tail(lead).unwrap();
    net.step_signals();
    assert_eq!(&net.edges[0].as_ref().unwrap().lane_reservations[..2], &[Some(lead); 2]);
    assert!(net.can_couple_car(rear, 2));
    // The width check and the delivery must agree. Stop at the payment
    // callback so the test need not create any artificial rolling stock.
    let before = net.trains.clone();
    assert_eq!(net.couple_with(rear, 2, 120, || Err("ready to pay")), Err("ready to pay"));
    assert_eq!(net.trains, before);
    // Conversely the rear car occupies the extension of the front train.
    assert!(net.couple_with(lead, 2, 120, || panic!("overlap was charged")).is_err());
}

#[test]
fn rail_staggered_split_can_use_a_clear_siding_ahead_of_a_broad_tail() {
    let mut r = flat_rail_range([1024, 96, 1024], Vec::new(), Vec::new());
    for z in [410, 600] {
        r.add_prebuilt_rail_for_test(&[[120, 16, z], [890, 16, z]], 3, true).unwrap();
    }
    let nose = Fx::from_int(650);
    let rear = r.spawn_rail_train_at(true, 3, 1, nose, 1, &[(RangeUnitKind::RailDeck, 3, 2)]).unwrap();
    let lead = r.spawn_rail_train_at(true, 2, 0, nose, 1, &[
        (RangeUnitKind::RailDeck, 2, 2), (RangeUnitKind::RailWagon, 1, 2),
    ]).unwrap();
    // Disconnected parallel tracks require explicitly selecting both trains.
    assert_eq!(r.nearest_rail_partner(lead), None);
    assert_eq!(r.build_replica().unwrap().nearest_rail_partner(lead), None);
    let net = r.rails.as_mut().unwrap();
    net.couple_trains(lead, rear).unwrap();
    let cars = net.trains[usize::from(lead)].as_ref().unwrap().cars.clone();
    assert_eq!(net.uncouple_tail(lead), Ok(rear));
    net.step_signals();
    assert_eq!(&net.edges[0].as_ref().unwrap().lane_reservations[..3], &[Some(rear); 3]);
    let middle = net.uncouple_tail(lead).unwrap();
    for (index, id) in [lead, middle, rear].into_iter().enumerate() {
        let train = net.trains[usize::from(id)].as_ref().unwrap();
        assert_eq!(train.cars[0].unit_id, cars[index].unit_id);
        assert_eq!(train.s.sub(train.cars[0].offset_s), nose.sub(cars[index].offset_s));
    }
}

#[test]
fn rail_shared_lane_uses_positions_when_the_lowest_id_is_behind() {
    let mut r = flat_rail_range([1024, 96, 1024], Vec::new(), Vec::new());
    r.add_prebuilt_rail_for_test(&[[120, 16, 512], [890, 16, 512]], 2, true).unwrap();
    let loco = (RangeUnitKind::RailLoco, 1, 2);
    let wagon = (RangeUnitKind::RailWagon, 1, 2);
    let rear = r.spawn_rail_train_at(true, 1, 0, Fx::from_int(620), 1, &[wagon]).unwrap();
    let lead = r.spawn_rail_train_at(true, 1, 0, Fx::from_int(620), 1, &[loco, wagon]).unwrap();
    let net = r.rails.as_mut().unwrap();
    net.couple_trains(lead, rear).unwrap();
    let cars = net.trains[usize::from(lead)].as_ref().unwrap().cars.clone();
    let last = net.uncouple_tail(lead).unwrap();
    assert_eq!(last, rear);
    assert!(last < lead);
    net.step_signals();
    let lane = net.trains[usize::from(lead)].as_ref().unwrap().lane_offset;
    assert_eq!(net.edges[0].as_ref().unwrap().lane_reservations[usize::from(lane)], Some(last));

    // The lead does not own the signal, but still physically owns its cars.
    let middle = net.uncouple_tail(lead).unwrap();
    net.step_signals();
    for (index, id) in [lead, middle, last].into_iter().enumerate() {
        let t = net.trains[usize::from(id)].as_ref().unwrap();
        assert_eq!(t.lane_offset, lane);
        assert_eq!(t.cars[0].unit_id, cars[index].unit_id);
        assert_eq!(t.s.sub(t.cars[0].offset_s), Fx::from_int(620).sub(cars[index].offset_s));
    }
    // Skipping the middle would superimpose the rear wagon on top of it.
    assert!(net.couple_trains(lead, last).is_err());
    net.couple_trains(middle, last).unwrap();
    net.step_signals();
    net.couple_trains(lead, middle).unwrap();
    assert_eq!(net.trains[usize::from(lead)].as_ref().unwrap().cars, cars);
}

#[test]
fn rail_depot_and_switching_do_not_overwrite_a_hidden_tail() {
    let mut r = flat_rail_range([1024, 96, 1024], Vec::new(), Vec::new());
    for (id, (z, nose, dir)) in [(390, 620, 1), (646, 150, -1)].into_iter().enumerate() {
        r.add_prebuilt_rail_for_test(&[[120, 16, z], [890, 16, z]], 2, true).unwrap();
        let loco = (RangeUnitKind::RailLoco, 1, 2);
        let wagon = (RangeUnitKind::RailWagon, 1, 2);
        let front = r.spawn_rail_train_at(true, 1, id as u16, Fx::from_int(nose), dir, &[loco, wagon]).unwrap();
        let next = r.spawn_rail_train_at(true, 1, id as u16, Fx::from_int(nose), dir, &[loco]).unwrap();
        let net = r.rails.as_mut().unwrap();
        let tail = net.uncouple_tail(front).unwrap();
        net.step_signals();
        let claims = net.edges[id].as_ref().unwrap().lane_reservations;
        assert_eq!(&claims[..2], &[Some(front), Some(next)]);
        let before = net.trains.clone();
        let payment = net.couple_with(front, 1, 120, || panic!("charged a blocked delivery"));
        assert_eq!(payment, Err("no clearance for new car"));
        assert_eq!(net.couple_trains(front, next), Err("no free lanes for coupled consist"));
        assert_eq!(net.trains, before);
        assert_eq!(net.edges[id].as_ref().unwrap().lane_reservations, claims);

        // Absorbing the front locomotive into the other line must uncover
        // the wagon immediately, even before a signal tick or a save.
        net.couple_trains(next, front).unwrap();
        assert_eq!(&net.edges[id].as_ref().unwrap().lane_reservations[..2], &[Some(tail), Some(next)]);
        assert!(net.edges[id].as_ref().unwrap().first_free_lane_offset(u16::MAX, 1).is_none());
    }
}

#[test]
fn rail_tail_keeps_platform_and_cargo_when_an_adjacent_lane_is_occupied() {
    use super::rail::{DepotOrder, RailDepotState};
    let mut r = flat_rail_range([1024, 96, 1024], Vec::new(), Vec::new());
    for z in [410, 600] {
        r.add_prebuilt_rail_for_test(&[[120, 16, z], [890, 16, z]], 3, true).unwrap();
    }
    let diesel = (RangeUnitKind::RailLoco, 1, 2);
    let deck = (RangeUnitKind::RailDeck, 2, 2);
    let lead = r.spawn_rail_train_at(true, 2, 0, Fx::from_int(640), 1,
        &[diesel, (RangeUnitKind::RailWagon, 1, 2), deck]).unwrap();
    let blocker = r.spawn_rail_train_at(true, 1, 0, Fx::from_int(640), 1, &[diesel]).unwrap();
    let net = r.rails.as_ref().unwrap();
    let consist = net.trains[usize::from(lead)].as_ref().unwrap();
    let stock = consist.cars[1].cargo.unwrap();
    let platform = consist.cars[2].unit_id;
    r.matter.economy.ledger.generate(stock, 137);
    let before = net.trains.clone();
    let busy = net.edges[0].as_ref().unwrap().lane_reservations;
    assert_eq!(&busy[..3], &[Some(lead), Some(lead), Some(blocker)]);
    let signature = r.state_hash();
    assert_eq!(r.execute_command(Command::UncoupleTrain { train: lead }), Outcome::Rejected);
    assert_eq!(r.state_hash(), signature);
    let net = r.rails.as_mut().unwrap();
    assert_eq!(net.trains, before);
    assert_eq!(net.edges[0].as_ref().unwrap().lane_reservations, busy);
    assert_eq!(net.consist_of(platform), Some(lead));
    assert_eq!(r.matter.economy.ledger.held(stock), 137);

    // Remove the neighbouring consist but leave a targeted delivery behind.
    // The vacant slot is not a valid new identity for the detached platform.
    net.trains[usize::from(blocker)] = None;
    net.edges[0].as_mut().unwrap().release_train(blocker);
    net.depots.push(RailDepotState {
        unit_id: 0, edge: 0, s: Fx::from_int(640), lanes: 3, allied: true,
        queue: vec![DepotOrder {
            kind: RangeUnitKind::RailWagon, lanes_w: 1, len_slots: 2,
            target_train: Some(blocker), ticks_left: 2, total_ticks: 2,
            paid_iu: 0, cost_iu: 1, escrow: None,
        }],
    });
    let detached = net.uncouple_tail(lead).unwrap();
    assert_ne!(detached, blocker);
    assert_eq!(net.consist_of(platform), Some(detached));
    let lane = &net.edges[0].as_ref().unwrap().lane_reservations[..3];
    assert_eq!(lane, &[Some(lead), Some(detached), Some(detached)]);
    assert_eq!(net.trains[usize::from(lead)].as_ref().unwrap().cars.len(), 2);
    assert_eq!(net.trains[usize::from(detached)].as_ref().unwrap().cars.len(), 1);
    // A real order follows the target when the two trains join again.
    net.depots[0].queue[0].target_train = Some(detached);
    assert_eq!(net.available_train_id(), Some(blocker));
    net.couple_trains(lead, detached).unwrap();
    assert_eq!(net.depots[0].queue[0].target_train, Some(lead));
    assert_eq!(net.consist_of(platform), Some(lead));
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn rail_coupling_rejoins_a_long_train_after_the_locomotive_crosses_a_switch() {
    let mut r = flat_rail_range([1024, 128, 512], Vec::new(), Vec::new());
    r.add_prebuilt_rail_for_test(&[[100, 16, 320], [600, 16, 320]], 1, true).unwrap();
    r.add_prebuilt_rail_for_test(&[[600, 16, 320], [900, 16, 320]], 1, true).unwrap();
    let wagon = (RangeUnitKind::RailWagon, 1, 2);
    let lead = r.spawn_rail_train_at(true, 1, 1, Fx::from_int(160), 1,
        &[(RangeUnitKind::RailLoco, 1, 2), wagon, wagon]).unwrap();
    let net = r.rails.as_mut().unwrap();
    let train = net.trains[usize::from(lead)].as_mut().unwrap();
    train.trail.push((0, 1, 0));
    let cars = train.cars.clone();
    let tail = cars.last().unwrap().unit_id;
    assert_eq!(r.execute_command(Command::UncoupleTrain { train: lead }), Outcome::Applied);
    let rear = r.consist_of(tail).unwrap();
    assert_ne!(lead, rear);
    let dx = r.units[cars[0].unit_id].motion.pos[0].sub(r.units[tail].motion.pos[0]).abs();
    assert!(dx > Fx::from_int(220));
    assert_eq!(r.nearest_rail_partner(lead), Some(rear));
    assert_eq!(r.build_replica().unwrap().nearest_rail_partner(lead), Some(rear));

    // Now the *entire* lead, including the nominal gap, is beyond the
    // switch. The rear remains on the previous leg, still within 180.
    let net = r.rails.as_mut().unwrap();
    let last = net.trains[usize::from(lead)].as_mut().unwrap();
    let tail = last.cars.last().unwrap();
    last.s = tail.offset_s.add(Fx::from_int(tail.length_cells / 2 + 12));
    assert!(last.s < net.edges[1].as_ref().unwrap().total_len);
    let limit = net.edges[0].as_ref().unwrap().total_len.sub(Fx::from_int(168));
    net.trains[usize::from(rear)].as_mut().unwrap().s = limit.sub(Fx::from_ratio(1, 4));
    assert_eq!(r.nearest_rail_partner(lead), None);
    assert_eq!(r.build_replica().unwrap().nearest_rail_partner(lead), None);
    r.rails.as_mut().unwrap().trains[usize::from(rear)].as_mut().unwrap().s = limit;
    assert_eq!(r.nearest_rail_partner(lead), Some(rear));
    let mut replica = r.build_replica().unwrap();
    assert_eq!(replica.nearest_rail_partner(lead), Some(rear));
    assert_eq!(replica.execute_command(Command::CoupleTrains { lead, rear }), Outcome::Applied);
    assert_eq!(r.execute_command(Command::CoupleTrains { lead, rear }), Outcome::Applied);
    let net = r.rails.as_ref().unwrap();
    assert_eq!(net.trains[usize::from(lead)].as_ref().unwrap().cars, cars);
}

#[test]
fn rail_coupling_single_selection_follows_the_tail_of_long_platforms_in_either_direction() {
    let mut r = flat_rail_range([1024, 128, 1024], Vec::new(), Vec::new());
    let deck = (RangeUnitKind::RailDeck, 1, 4);
    for (i, (z, dir, s)) in [(280, 1, 680), (680, -1, 140)].into_iter().enumerate() {
        let edge = r.add_prebuilt_rail_for_test(&[[100, 16, z], [920, 16, z]], 2, true).unwrap();
        let lead = r.spawn_rail_train_at(true, 1, edge, Fx::from_int(s), dir, &[deck, deck]).unwrap();
        let other = r.spawn_rail_train_at(true, 1, edge, Fx::from_int(s), dir, &[deck]).unwrap();
        assert_eq!(r.nearest_rail_partner(lead), None, "the other nose is beside the front");
        let rear = r.rails.as_mut().unwrap().uncouple_tail(lead).unwrap();
        assert_eq!(r.nearest_rail_partner(lead), Some(rear), "direction {i}");
        let train = r.rails.as_mut().unwrap().trains[usize::from(rear)].as_mut().unwrap();
        train.vel = Fx::ONE;
        assert_eq!(r.nearest_rail_partner(lead), None);
        let train = r.rails.as_mut().unwrap().trains[usize::from(rear)].as_mut().unwrap();
        train.vel = Fx::ZERO;
        train.allied = false;
        assert_eq!(r.nearest_rail_partner(lead), None);
        let train = r.rails.as_mut().unwrap().trains[usize::from(rear)].as_mut().unwrap();
        train.allied = true;
        train.dir = -dir;
        assert_eq!(r.nearest_rail_partner(lead), None);
        // The candidate on the adjacent lane is flush with the tail. The
        // one on the lead lane sits just two cells back, inside the gap.
        // Absorbing the adjacent car would displace this nearer-lane car.
        let net = r.rails.as_mut().unwrap();
        let tail = Fx::from_int(s - i32::from(dir)*240).add(Fx::from_ratio(1, 4));
        let same = net.trains[usize::from(rear)].as_mut().unwrap();
        same.dir = dir;
        same.s = tail.sub(Fx::from_int(i32::from(dir)*2));
        net.trains[usize::from(other)].as_mut().unwrap().s = tail;
        net.trains[usize::from(lead)].as_mut().unwrap().s = Fx::from_int(s).add(Fx::from_ratio(1, 4));
        let mut replica = r.build_replica().unwrap();
        for view in [&r, &replica] {
            assert_eq!(view.nearest_rail_partner(lead), Some(rear));
            assert_eq!(view.rail_partner_in_selection(lead, &[other, rear]), Some(rear));
            assert_eq!(view.rail_partner_in_selection(lead, &[other]), None);
        }
        assert_eq!(replica.execute_command(Command::CoupleTrains { lead, rear: other }), Outcome::Rejected);
        assert_eq!(replica.execute_command(Command::CoupleTrains { lead, rear }), Outcome::Applied);
        assert_eq!(r.execute_command(Command::CoupleTrains { lead, rear }), Outcome::Applied);
        assert!(r.rails.as_ref().unwrap().trains[usize::from(other)].is_some());
    }
}

#[test]
fn rail_coupling_skips_a_nose_that_cannot_fit_its_full_length() {
    let mut r = flat_rail_range([896, 128, 512], vec![], vec![]);
    let edge = r.add_prebuilt_rail_for_test(&[[96, 16, 260], [800, 16, 260]], 3, true).unwrap();
    let wagon = (RangeUnitKind::RailWagon, 1, 2);
    let lead = r.spawn_rail_train_at(true, 1, edge, Fx::from_int(620), 1,
        &[(RangeUnitKind::RailLoco, 1, 2), wagon]).unwrap();
    let long = r.spawn_rail_train_at(true, 1, edge, Fx::from_int(484), 1,
        &[(RangeUnitKind::RailDeck, 1, 4)]).unwrap();
    let short = r.spawn_rail_train_at(true, 1, edge, Fx::from_int(480), 1, &[wagon]).unwrap();
    // A rolling wagon on the lead lane ends at 338. The extended consist
    // would start at 234 with the long deck, or at 354 with the short car.
    let net = r.rails.as_mut().unwrap();
    let obstacle = net.uncouple_tail(lead).unwrap();
    let moving = net.trains[usize::from(obstacle)].as_mut().unwrap();
    moving.s = Fx::from_int(338);
    moving.vel = Fx::ONE;
    let mut replica = r.build_replica().unwrap();
    for view in [&r, &replica] {
        assert_eq!(view.nearest_rail_partner(lead), Some(short));
        assert_eq!(view.rail_partner_in_selection(lead, &[long, short]), Some(short));
        assert_eq!(view.rail_partner_in_selection(lead, &[long]), None);
        use super::rail::RailCouplingIssue as Issue;
        assert_eq!(view.rail_coupling_preview(lead, &[short]), Ok(short));
        assert_eq!(view.rail_coupling_preview(lead, &[long]), Err(Issue::Space));
        assert_eq!(view.rail_coupling_preview(lead, &[obstacle]), Err(Issue::Rear));
        assert_eq!(view.rail_coupling_preview(obstacle, &[lead]), Err(Issue::Lead));
        assert_eq!(view.rail_coupling_preview(lead, &[long, obstacle]), Err(Issue::Selection));
    }
    for view in [&mut replica, &mut r] {
        assert_eq!(view.execute_command(Command::CoupleTrains { lead, rear: long }), Outcome::Rejected);
        assert_eq!(view.execute_command(Command::CoupleTrains { lead, rear: short }), Outcome::Applied);
    }
}

#[test]
fn rail_coupling_checks_long_tail_height_and_width_on_neighbouring_tracks() {
    let mut r = flat_rail_range([1024, 192, 640], vec![], vec![]);
    for (z, width) in [(200, 1), (300, 1), (396, 2)] {
        r.add_prebuilt_rail_for_test(&[[96, 16, z], [944, 16, z]], width, true).unwrap();
    }
    let deck = (RangeUnitKind::RailDeck, 1, 4);
    let lead = r.spawn_rail_train_at(true, 1, 0, Fx::from_int(790), 1, &[deck, deck]).unwrap();
    let rear = r.spawn_rail_train_at(true, 1, 1, Fx::from_int(290), 1, &[deck]).unwrap();
    let broad = r.spawn_rail_train_at(true, 2, 2, Fx::from_int(290), 1,
        &[(RangeUnitKind::RailDeck, 2, 4)]).unwrap();
    let mut replica = r.build_replica().unwrap();
    for view in [&r, &replica] {
        assert_eq!(view.nearest_rail_partner(lead), None);
        assert_eq!(view.rail_partner_in_selection(lead, &[broad, rear]), Some(rear));
        use super::rail::RailCouplingIssue as Issue;
        assert_eq!(view.rail_coupling_preview(lead, &[]), Err(Issue::Tail));
        assert_eq!(view.rail_coupling_preview(lead, &[broad]), Err(Issue::Width));
    }
    for view in [&mut replica, &mut r] {
        assert_eq!(view.execute_command(Command::CoupleTrains { lead, rear: broad }), Outcome::Rejected);
    }

    // Isolate the deck-height test from construction and grade policy:
    // lift just the sampled rear half, leave both noses at ground level.
    let net = r.rails.as_mut().unwrap();
    let original = net.chord_luts[&0].clone();
    for cs in std::sync::Arc::make_mut(&mut net.chord_luts).get_mut(&0).unwrap().iter_mut().take(51) {
        cs.pos[1] = Fx::from_int(112);
    }
    net.trains[usize::from(rear)].as_mut().unwrap().s = Fx::from_int(790);
    let mut raised = r.build_replica().unwrap();
    for view in [&mut raised, &mut r] {
        assert_eq!(view.rail_coupling_preview(lead, &[rear]), Err(super::rail::RailCouplingIssue::Level));
        assert_eq!(view.execute_command(Command::CoupleTrains { lead, rear }), Outcome::Rejected);
    }
    let net = r.rails.as_mut().unwrap();
    std::sync::Arc::make_mut(&mut net.chord_luts).insert(0, original);
    net.trains[usize::from(rear)].as_mut().unwrap().s = Fx::from_int(290);
    for view in [&mut replica, &mut r] {
        assert_eq!(view.execute_command(Command::CoupleTrains { lead, rear }), Outcome::Applied);
    }
}

#[test]
fn rail_coupling_rejects_another_level_without_moving_the_wagon() {
    let mut r = flat_rail_range([1024, 192, 512], Vec::new(), Vec::new());
    for (y, z) in [(16, 224), (112, 320)] {
        r.add_prebuilt_rail_for_test(&[[100, y, z], [900, y, z]], 1, true).unwrap();
    }
    let lead = r.spawn_rail_train_at(true, 1, 0, Fx::from_int(640), 1,
        &[(RangeUnitKind::RailLoco, 1, 2)]).unwrap();
    let rear = r.spawn_rail_train_at(true, 1, 1, Fx::from_int(640), 1,
        &[(RangeUnitKind::RailWagon, 1, 2)]).unwrap();
    assert_eq!(r.nearest_rail_partner(lead), None);
    let mut replica = r.build_replica().unwrap();
    assert_eq!(replica.nearest_rail_partner(lead), None);
    assert_eq!(replica.execute_command(Command::CoupleTrains { lead, rear }), Outcome::Rejected);
    let before = r.state_hash();
    assert_eq!(r.execute_command(Command::CoupleTrains { lead, rear }), Outcome::Rejected);
    assert_eq!(r.state_hash(), before);
}

#[test]
fn rail_coupling_replays_recorded_split_and_rejoin_across_snapshot() {
    use super::battle::commands::runtime::{read_recorded_command, save_recorded_command};
    use fx::blob::Blob;
    let mut world = flat_rail_range([1024, 128, 512], vec![], vec![]);
    let edge = world
        .add_prebuilt_rail_for_test(&[[100, 16, 256], [920, 16, 256]], 1, true)
        .unwrap();
    let lead = world
        .spawn_rail_train_at(
            true, 1, edge, Fx::from_int(680), 1,
            &[(RangeUnitKind::RailLoco, 1, 2), (RangeUnitKind::RailWagon, 1, 2)],
        )
        .unwrap();
    world.step();
    let before = world.snapshot();
    world.start_battle_command_capture(2).unwrap();
    let split = Command::UncoupleTrain { train: lead };
    assert_eq!(world.execute_command(split), Outcome::Applied);
    world.step();
    let rear = world.nearest_rail_partner(lead).expect("detached wagon");
    let join = Command::CoupleTrains { lead, rear };
    assert_eq!(world.execute_command(join), Outcome::Applied);
    let trace = world.finish_battle_command_capture().unwrap();
    assert_eq!(trace.omitted, 0);
    assert_eq!(trace.records.len(), 2);
    assert_eq!(trace.records[0].command, split);
    assert_eq!(trace.records[1].command, join);

    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let mut replay = BlastRange::restore(cfg, &before).expect("stationary train");
    for event in &trace.records {
        let mut bytes = Blob::default();
        save_recorded_command(&mut bytes, event.command);
        let (cmd, used) = read_recorded_command(&bytes.v).unwrap();
        assert_eq!(used, bytes.v.len());
        if replay.tick < event.assigned_tick {
            replay.step();
        }
        assert_eq!(replay.tick, event.assigned_tick);
        assert_eq!(replay.execute_command(cmd), event.outcome);
    }
    assert_eq!(replay.tick, world.tick);
    assert_eq!(replay.state_hash(), world.state_hash());
    for _ in 0..3 {
        world.step();
        replay.step();
        assert_eq!(replay.state_hash(), world.state_hash());
    }
}

#[test]
fn rail_failed_coupling_does_not_vacate_the_rear_edge() {
    let mut r = flat_rail_range([768, 96, 768], Vec::new(), Vec::new());
    for z in [300, 490] {
        r.add_prebuilt_rail_for_test(&[[120, 16, z], [650, 16, z]], 3, true).unwrap();
    }
    let single = [(RangeUnitKind::RailLoco, 1, 2)];
    let lead = r.spawn_rail_train_at(true, 1, 0, Fx::from_int(450), 1, &single).unwrap();
    let _obstacle = r.spawn_rail_train_at(true, 1, 0, Fx::from_int(450), 1, &single).unwrap();
    let rear = r.spawn_rail_train_at(true, 2, 1, Fx::from_int(450), 1,
        &[(RangeUnitKind::RailDeck, 2, 2)]).unwrap();
    let mut replica = r.build_replica().unwrap();
    assert_eq!(replica.rail_partner_in_selection(lead, &[rear]), None);
    assert_eq!(replica.execute_command(Command::CoupleTrains { lead, rear }), Outcome::Rejected);
    let net = r.rails.as_mut().unwrap();
    let reservations = |n: &super::rail::RailNetwork| {
        n.edges.iter().flatten().map(|edge| edge.lane_reservations).collect::<Vec<_>>()
    };
    let before = reservations(net);
    let consists = net.trains.clone();
    assert_eq!(net.couple_trains(lead, rear), Err("no free lanes for coupled consist"));
    assert_eq!(reservations(net), before);
    assert_eq!(net.trains, consists);
}

#[test]
fn rail_multi_lane_routing_sharing_and_conserved_construction() {
    let mut r = flat_rail_range([1024, 96, 1024], Vec::new(), Vec::new());
    // Seed allied store so progressive construction can pay for concrete & steel voxels.
    let store = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    r.matter.economy.ledger.generate(store, 200_000_000);
    assert!(r.matter.economy.ledger.balanced());

    // Build a 3-lane mainline (edge 0, prebuilt) branching at [500, 16, 400] into:
    // - 1-lane spur (edge 1, progressive conserved build!)
    // - 3-lane heavy branch (edge 2, prebuilt)
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [500, 16, 400]], 3, true)
        .unwrap();
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[500, 16, 400], [820, 16, 400], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Applied
    );
    r.add_prebuilt_rail_for_test(&[[500, 16, 400], [500, 16, 780]], 3, true)
        .unwrap();

    // Step until progressive conserved construction completes edge 1; check Ledger every tick!
    for _ in 0..40 {
        r.step();
        assert!(
            r.matter.economy.ledger.balanced(),
            "Ledger conservation violated during rail construction!"
        );
    }
    assert!(
        r.rails.as_ref().unwrap().edge_passable(1),
        "progressively built 1-lane spur must become Operational"
    );

    // Spawn 1-lane scout train AND 2-lane medium train simultaneously on the 3-lane mainline!
    let scout = r
        .spawn_rail_train_at(true, 1, 0, Fx::from_int(140), 1, &[(RangeUnitKind::RailLoco, 1, 2)])
        .expect("1-lane train fits on 3-lane track");
    let medium = r
        .spawn_rail_train_at(
            true,
            2,
            0,
            Fx::from_int(140),
            1,
            &[(RangeUnitKind::RailLoco, 2, 2), (RangeUnitKind::RailDeck, 2, 2)],
        )
        .expect("2-lane train shares remaining 2 lanes on 3-lane track");

    // Verify independent lane offsets [0..1] vs [1..3].
    {
        let rails = r.rails.as_ref().unwrap();
        let t_scout = rails.trains[usize::from(scout)].as_ref().unwrap();
        let t_med = rails.trains[usize::from(medium)].as_ref().unwrap();
        assert_eq!(t_scout.lane_offset, 0);
        assert_eq!(t_med.lane_offset, 1);
    }

    // 1-lane scout CAN dispatch onto the 1-lane spur (edge 1); 2-lane train MUST be rejected from 1-lane spur,
    // yet CAN dispatch onto the 3-lane heavy branch (edge 2)!
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: scout,
            target_edge: 1,
            target_s: 260,
        }),
        Outcome::Applied
    );
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: medium,
            target_edge: 1,
            target_s: 260,
        }),
        Outcome::Rejected
    );
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: medium,
            target_edge: 2,
            target_s: 260,
        }),
        Outcome::Applied
    );

    for _ in 0..120 {
        r.step();
    }
    let rails = r.rails.as_ref().unwrap();
    assert_eq!(rails.trains[usize::from(scout)].as_ref().unwrap().edge, 1);
    assert_eq!(rails.trains[usize::from(medium)].as_ref().unwrap().edge, 2);
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn rail_trench_cover_and_crater_derailment() {
    // Author two raised rock embankments flanking z = 360..440 (trench walls 32 cells high = 3.2 m).
    let wall_n = RangeBlock {
        min: [100, 16, 300],
        max: [800, 48, 360],
        material: 6,
    };
    let wall_s = RangeBlock {
        min: [100, 16, 440],
        max: [800, 48, 500],
        material: 6,
    };
    let mut r = flat_rail_range([1024, 96, 1024], vec![wall_n, wall_s], Vec::new());

    r.add_prebuilt_rail_for_test(&[[140, 16, 400], [740, 16, 400]], 1, true)
        .unwrap();

    // Track laid inside the excavated corridor must classify as SectionKind::Trench!
    {
        let rails = r.rails.as_ref().unwrap();
        let sec0 = rails.sections[0].as_ref().unwrap();
        assert_eq!(sec0.kind, SectionKind::Trench);
        assert!(sec0.trench_depth >= rails.tuning.trench_cover_depth_cells);
    }

    // Real 3D LOS from an enemy shooter at z=240 (outside north trench wall) to the
    // sunken train at z=400, y=28 must be physically occluded by the rock wall!
    let blocked = !voxel::los::line_of_sight(&r.world, (400, 28, 240), (400, 28, 400)).clear;
    assert!(blocked, "fortified trench wall must physically block flat 3D LOS");

    // Spawn and accelerate a train down the trench.
    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(100),
            1,
            &[(RangeUnitKind::RailLoco, 1, 2), (RangeUnitKind::RailWagon, 1, 2)],
        )
        .unwrap();
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 0,
            target_s: 560,
        }),
        Outcome::Applied
    );
    for _ in 0..25 {
        r.step();
    }
    assert!(
        r.rails.as_ref().unwrap().train_speed_cells_s(tid) > Fx::from_int(20),
        "train must accelerate down the trench"
    );

    // Blast a deep crater right ahead of the moving train across the next section!
    let lead_x = r.units[r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[0]
        .unit_id]
        .motion
        .pos[0]
        .to_int_trunc();
    for y in 4..=18 {
        for z in 380..=420 {
            for x in (lead_x + 30)..=(lead_x + 190).min(730) {
                r.world.queue_dig(x as u32, y as u32, z as u32);
            }
        }
    }
    r.world.flush();
    r.world_changed.columns(
        ((lead_x + 30)..=(lead_x + 190).min(730))
            .flat_map(|x| (380..=420).map(move |z| [x, z])),
    );

    // Step until the train hits the broken section and derails!
    let mut derailed = false;
    for _ in 0..40 {
        r.step();
        if r.rails.as_ref().unwrap().trains[usize::from(tid)]
            .as_ref()
            .unwrap()
            .state
            == TrainState::DerailSettled
        {
            derailed = true;
            break;
        }
    }
    assert!(derailed, "high-speed train entering cratered track section must derail");
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn moving_buildings_on_wide_deck_and_one_way_mobile_shield() {
    let mut r = flat_rail_range(
        [1024, 96, 1024],
        Vec::new(),
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::TurretT1,
                allied: true,
                at: [200, 16, 200],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::PowerPlantT1,
                allied: true,
                at: [360, 16, 200],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::ArtilleryTurretT2,
                allied: true,
                at: [300, 16, 560],
                weapon: None,
            },
        ],
    );
    let turret_id = 2usize;
    let plant_id = 3usize;
    let arty_id = 4usize;

    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [860, 16, 400]], 3, true)
        .unwrap();

    // Spawn a 3-lane front-pushing fortress consist: twin side-by-side locos + 3-lane x 3-slot flat deck.
    let tid = r
        .spawn_rail_train_at(
            true,
            3,
            0,
            Fx::from_int(320),
            1,
            &[(RangeUnitKind::RailLoco, 2, 2), (RangeUnitKind::RailDeck, 3, 3)],
        )
        .unwrap();
    let deck_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[1]
        .unit_id;

    // Mount real TurretT1, PowerPlantT1, and ArtilleryTurretT2 directly onto the 3-lane RailDeck
    // with non-overlapping deck placements!
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: turret_id,
            offset: [56, 16, -34],
            yaw: 0,
        }),
        Outcome::Applied
    );
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: plant_id,
            offset: [0, 16, 36],
            yaw: 0,
        }),
        Outcome::Applied
    );
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: arty_id,
            offset: [-36, 16, -24],
            yaw: 0,
        }),
        Outcome::Applied
    );
    assert!(!r.is_immobile(turret_id), "mounted turret must be mobile");

    // Attach a moving one-way faction RangeShield dome to the deck!
    let sh_idx = r.spawn_unit_owned_shield(deck_uid, 90).unwrap();

    // Verify stop-and-brace increments while stationary!
    for _ in 0..22 {
        r.step();
    }
    assert!(
        r.rails.as_ref().unwrap().trains[usize::from(tid)]
            .as_ref()
            .unwrap()
            .brace_ticks
            >= 20,
        "stationary heavy artillery deck must finish stop-and-brace lock"
    );

    let start_turret_x = r.units[turret_id].motion.pos[0];
    let start_shield_x = r.shields[sh_idx].at[0];

    // Dispatch the fortress train forward and verify turret, plant, and shield move together!
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 0,
            target_s: 680,
        }),
        Outcome::Applied
    );
    for _ in 0..45 {
        r.step();
    }
    assert!(
        r.units[turret_id].motion.pos[0] > start_turret_x.add(Fx::from_int(50)),
        "mounted TurretT1 must travel along with its RailDeck"
    );
    assert!(
        r.shields[sh_idx].at[0] > start_shield_x + 50,
        "owned mobile RangeShield must track its moving host deck"
    );
    assert_eq!(
        r.rails.as_ref().unwrap().trains[usize::from(tid)]
            .as_ref()
            .unwrap()
            .brace_ticks,
        0,
        "moving heavy artillery deck must release brace lock"
    );

    // One-way dome check: allied outbound shot from inside passes cleanly (`None`);
    // enemy inbound shot from outside is intercepted (`Some(sh_idx)`)!
    let center = r.shields[sh_idx].at;
    let outside = [center[0] + 130, center[1], center[2]];
    assert_eq!(
        r.dome_crossed_for(center, outside, Some(true)),
        None,
        "allied outbound fire must exit freely through its own train dome"
    );
    assert_eq!(
        r.dome_crossed_for(outside, center, Some(false)),
        Some(sh_idx),
        "enemy inbound fire must be intercepted by the moving train dome"
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn native_horizontal_tunnel_boring_fills_ore_wagons_and_conserves_matter() {
    // Solid cohesive rock ridge (mat = 6) rising to y = 84 across x = 340..560.
    let mountain = RangeBlock {
        min: [340, 16, 260],
        max: [560, 84, 540],
        material: 6,
    };
    let mut r = flat_rail_range([1024, 112, 1024], vec![mountain], Vec::new());

    // Build approach track right up to the mountain face.
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [340, 16, 400]], 1, true)
        .unwrap();

    // Spawn RailBorer «Крот» nose + RailWagon + RailLoco facing +X into the mountain.
    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(215),
            1,
            &[
                (RangeUnitKind::RailBorer, 1, 2),
                (RangeUnitKind::RailWagon, 1, 2),
                (RangeUnitKind::RailLoco, 1, 2),
            ],
        )
        .unwrap();
    let wagon_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[1]
        .unit_id;

    assert_eq!(
        r.execute_command(Command::ToggleRailBore {
            train: tid,
            enabled: true,
        }),
        Outcome::Applied
    );
    for _ in 0..20 {
        r.step();
    }

    // Tunnel gallery inside rock mountain at y=28 must now be hollowed out while
    // overhead cohesive rock roof at y=76 remains solid!
    assert!(!r.world.solid(344, 28, 400), "RailBorer must carve horizontal tunnel opening");
    assert!(r.world.solid(344, 76, 400), "cohesive rock roof above tunnel must stay intact");

    let (held, cap) = r.tank_fill(wagon_uid).expect("RailWagon exposes live cargo fill");
    assert!(held > 0 && held <= cap, "excavated tunnel rock must load into trailing RailWagon");
    assert!(
        r.matter.economy.ledger.balanced(),
        "horizontal tunnel boring must preserve Ledger balance to 1 IU"
    );
}

#[test]
fn rail_snapshot_restore_multiworker_and_published_frame_parity() {
    let mut r = flat_rail_range(
        [1024, 96, 1024],
        Vec::new(),
        vec![RangeUnitDef {
            kind: RangeUnitKind::TurretT1,
            allied: true,
            at: [200, 16, 400],
            weapon: None,
        }],
    );
    let turret_id = 2usize;

    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [820, 16, 400]], 2, true)
        .unwrap();
    assert_eq!(
        r.execute_command(Command::AddRailCrossing { edge: 0, s: 420 }),
        Outcome::Applied
    );

    let tid = r
        .spawn_rail_train_at(
            true,
            2,
            0,
            Fx::from_int(180),
            1,
            &[
                (RangeUnitKind::RailLoco, 2, 2),
                (RangeUnitKind::RailDeck, 2, 2),
                (RangeUnitKind::RailWagon, 1, 2),
            ],
        )
        .unwrap();
    let deck_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[1]
        .unit_id;
    let wagon_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[2]
        .unit_id;
    let wagon_cid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[2]
        .cargo
        .unwrap();
    r.matter.economy.ledger.generate(wagon_cid, 90_000_000);

    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: turret_id,
            offset: [0, 16, 0],
            yaw: 0,
        }),
        Outcome::Applied
    );
    r.spawn_unit_owned_shield(deck_uid, 80).unwrap();
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 0,
            target_s: 640,
        }),
        Outcome::Applied
    );

    for _ in 0..20 {
        r.step();
    }

    // Snapshot mid-transit via envelope 99 and restore onto 1-worker and 4-worker replicas!
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let snap = r.snapshot();
    let mut last_sec = ("none", 0usize, None);
    let mut restored_1 = BlastRange::restore_observed(cfg.clone(), &snap, |sec, off, uid| {
        last_sec = (sec, off, uid);
    })
    .unwrap_or_else(|| panic!("envelope 99 restore failed at {:?}", last_sec));
    let mut restored_4 =
        BlastRange::restore(cfg.clone(), &snap).expect("envelope 99 restore must succeed");
    assert!(restored_1.set_physics_workers(1));
    assert!(restored_1.set_navigation_workers(1));
    assert!(restored_4.set_physics_workers(4));
    assert!(restored_4.set_navigation_workers(4));
    assert_eq!(r.state_hash(), restored_1.state_hash());

    for _ in 0..35 {
        r.step();
        restored_1.step();
        restored_4.step();
    }
    assert_eq!(
        r.state_hash(),
        restored_1.state_hash(),
        "snapshot/restore mid-transit must stay bit-identical"
    );
    assert_eq!(
        restored_1.state_hash(),
        restored_4.state_hash(),
        "1-worker and 4-worker (physics + navigation) rail stepping must stay bit-identical"
    );

    // Verify PublishedSimFrame publishes PublishedRail, consist_of, & live wagon tank_fill to replica!
    let mut frame = super::published_frame::PublishedSimFrame::new();
    r.export_published_frame(&mut frame);
    let mut replica = BlastRange::restore(cfg, &snap).unwrap();
    replica.set_replica_mode(true);
    replica.apply_published_frame(&mut frame);
    let pub_rail = replica
        .published_rail
        .as_ref()
        .expect("PublishedRail must populate client replica");
    assert_eq!(pub_rail.trains.len(), 1);
    assert_eq!(pub_rail.crossings.len(), 1);
    assert_eq!(replica.consist_of(wagon_uid), Some(tid));
    assert_eq!(replica.tank_fill(wagon_uid), r.tank_fill(wagon_uid));
}

#[test]
fn rail_locomotive_bank_reserves_physical_width_and_bills_each_body_once() {
    let depot = 2;
    let mut r = flat_rail_range(
        [1024, 96, 1024],
        Vec::new(),
        vec![RangeUnitDef {
            kind: RangeUnitKind::RailDepot,
            allied: true,
            at: [520, 16, 400],
            weapon: None,
        }],
    );
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [820, 16, 400]], 2, true).unwrap();
    let bay = &r.rails.as_ref().unwrap().depots[0];
    let (edge, s) = (bay.edge, bay.s);
    let kind = RangeUnitKind::RailLoco;
    let tid = r.spawn_rail_train_at(true, 1, edge, s, 1, &[(kind, 1, 2)]).unwrap();
    let i = usize::from(tid);
    let e = usize::from(edge);
    let store = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    let single = r.rail_car_quote(depot, kind, 1, 2).unwrap();
    let bank = r.rail_car_quote(depot, kind, 2, 2).unwrap();
    assert_eq!(r.rail_car_quote(depot, kind, 0, 0), Some(single));
    assert_eq!(r.rail_car_quote(depot, kind, 8, 255), Some(bank));
    assert!(bank.0 > 2 * single.0, "two bodies plus drawbars");
    assert_eq!(bank.1, single.1);
    // Only one lane is free. A caller passing the planner gauge for a
    // service wagon must not block it or occupy the entire track.
    {
        let mut branch = r.fork_for_worker().expect("restore one free lane");
        let wagon = RangeUnitKind::RailWagon;
        let quote = branch.rail_car_quote(depot, wagon, 2, 4).unwrap();
        branch.matter.economy.ledger.generate(store, quote.0);
        let before = branch.matter.economy.ledger.held(store);
        assert_eq!(branch.execute_command(Command::QueueRailCar {
            depot, kind: wagon, lanes_w: 2, len_slots: 4, train: None,
        }), Outcome::Queued);
        let order = &mut branch.rails.as_mut().unwrap().depots[0].queue[0];
        assert_eq!((order.lanes_w, order.len_slots), (1, 2));
        order.ticks_left = 1;
        branch.step_rail_depots();
        let net = branch.rails.as_ref().unwrap();
        assert!(net.depots[0].queue.is_empty());
        let next = net.trains.iter().flatten().find(|t| t.id != tid).unwrap();
        assert_eq!((next.lanes, next.lane_offset), (1, 1));
        assert_eq!(branch.matter.economy.ledger.held(store), before - quote.0);
    }
    let roster = r.units.len();
    let containers = r.matter.economy.ledger.live_containers();
    assert_eq!(r.execute_command(Command::QueueRailCar {
        depot, kind, lanes_w: 2, len_slots: 255, train: Some(tid),
    }), Outcome::Queued);
    assert_eq!(r.rail_depot_progress(depot), Some((0, bank.1, 0, bank.0)));
    r.rails.as_mut().unwrap().depots[0].queue[0].ticks_left = 1;

    // A one-IU deficit cannot fund two motors with just one engine payment.
    let ledger = &mut r.matter.economy.ledger;
    ledger.sink(store, u64::MAX, crate::matter::Sink::ToEnergy);
    assert_eq!(ledger.generate(store, bank.0 - 1), bank.0 - 1);
    let stalled = |r: &mut BlastRange| {
        let funds = r.matter.economy.ledger.held(store);
        r.step_rail_depots();
        assert_eq!(r.matter.economy.ledger.held(store), funds);
        assert_eq!(r.matter.economy.ledger.live_containers(), containers);
        assert_eq!(r.units.len(), roster);
        let net = r.rails.as_ref().unwrap();
        assert_eq!(net.depots[0].queue[0].ticks_left, 1);
        assert_eq!(net.trains.iter().flatten().count(), 1);
        assert_eq!(net.trains[i].as_ref().unwrap().lanes, 1);
    };
    stalled(&mut r);
    assert_eq!(r.rail_depot_wait(depot), None, "only funding is missing");
    assert_eq!(r.matter.economy.ledger.generate(store, 1), 1);
    let blocker = tid + 1;
    assert!(r.rails.as_mut().unwrap().edges[e].as_mut().unwrap().reserve_lanes(blocker, 1, 1));
    stalled(&mut r);
    let coupling = Some(DepotWait::Coupling { train: tid });
    assert_eq!(r.rail_depot_wait(depot), coupling);
    r.rails.as_mut().unwrap().edges[e].as_mut().unwrap().release_train(blocker);
    // An order targeting the moving train is not permission to spawn another.
    r.rails.as_mut().unwrap().trains[i].as_mut().unwrap().vel = Fx(1);
    stalled(&mut r);
    assert_eq!(r.rail_depot_wait(depot), coupling);
    let t = r.rails.as_mut().unwrap().trains[i].as_mut().unwrap();
    t.vel = Fx::ZERO;
    t.s = Fx::from_int(160);
    stalled(&mut r);
    // A single locomotive would fit, but the tail cannot take another one.
    r.rails.as_mut().unwrap().depots[0].s = Fx::from_int(160);
    stalled(&mut r);
    assert_eq!(r.rail_depot_wait(depot), coupling);
    r.rails.as_mut().unwrap().depots[0].s = s;
    r.rails.as_mut().unwrap().trains[i].as_mut().unwrap().s = s;
    assert_eq!(r.rail_depot_wait(depot), None);
    r.step_rail_depots();

    let net = r.rails.as_ref().unwrap();
    assert!(net.depots[0].queue.is_empty());
    assert_eq!(r.units.len(), roster + 1);
    assert_eq!(r.matter.economy.ledger.live_containers(), containers + 1);
    assert_eq!(r.matter.economy.ledger.held(store), 0);
    assert!(r.matter.economy.ledger.balanced());
    let t = net.trains[i].as_ref().unwrap();
    let car = &t.cars[1];
    assert_eq!((t.lanes, car.lanes_w, car.side_locos), (2, 2, 2));
    assert_eq!(&net.edges[e].as_ref().unwrap().lane_reservations[..2], &[Some(tid); 2]);
    assert_eq!(r.units[car.unit_id].body.vol.nz, 76);
    assert_eq!(r.matter.template_matter(&r.units[car.unit_id]), bank.0);
    let replica = r.build_replica().expect("client receives the traction bank");
    assert_eq!(replica.units[car.unit_id].body.vol.nz, 76);
    assert_eq!(replica.units[car.unit_id].custom_rail_form(), Some((2,2)));
    assert!(replica.published_rail.as_ref().unwrap().custom_bodies
        .contains(&(car.unit_id,2,2)));
    let restored = r.fork_for_worker().expect("restore the paid traction bank");
    assert_eq!(restored.units[car.unit_id].body.vol.nz, 76);
    assert_eq!(restored.state_hash(), r.state_hash());
    r.units[depot].status.alive = false;
    assert_eq!(r.rail_car_quote(depot, kind, 2, 2), None);
}

#[test]
fn rail_loader_unloads_with_refining_yield_and_depot_assembles_cars() {
    let mut r = flat_rail_range(
        [1024, 96, 1024],
        Vec::new(),
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::RailLoader,
                allied: true,
                at: [320, 16, 400],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::RailDepot,
                allied: true,
                at: [520, 16, 400],
                weapon: None,
            },
        ],
    );
    let loader_uid = 2usize;
    let depot_uid = 3usize;

    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [820, 16, 400]], 3, true)
        .unwrap();

    // Register loader (UnloadFromTrain) and 3-lane depot on the 3-lane track.
    {
        let mut rails = r.rails.take().unwrap();
        rails
            .register_loader(
                loader_uid,
                [320, 16, 400],
                true,
                LoaderMode::UnloadFromTrain,
                &mut r.matter.economy.ledger,
            )
            .expect("loader snaps to track");
        rails
            .register_depot(depot_uid, [520, 16, 400], 3, true)
            .expect("depot snaps to track");
        r.rails = Some(rails);
    }

    // Spawn loaded ore train right under the RailLoader!
    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(200),
            1,
            &[(RangeUnitKind::RailLoco, 1, 2), (RangeUnitKind::RailWagon, 1, 2)],
        )
        .unwrap();
    let wagon_cid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[1]
        .cargo
        .unwrap();
    r.matter.economy.ledger.generate(wagon_cid, 40_000_000);
    let store = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    // Seed allied store so depot pays real conserved matter for the 2-lane RailDeck!
    r.matter.economy.ledger.generate(store, 200_000_000);
    let store_before = r.matter.economy.ledger.held(store);
    let wagon_before = r.matter.economy.ledger.held(wagon_cid);

    // Queue a 2-lane flat deck at the RailDepot (fast-forward ticks_left for unit test speed).
    assert_eq!(
        r.execute_command(Command::QueueRailCar {
            depot: depot_uid,
            kind: RangeUnitKind::RailDeck,
            lanes_w: 2,
            len_slots: 2,
            train: None,
        }),
        Outcome::Queued
    );
    let wide = r.rail_car_quote(depot_uid, RangeUnitKind::RailDeck, 2, 2).unwrap();
    let narrow = r.production_quote(depot_uid, RangeUnitKind::RailDeck).unwrap();
    assert!(wide.0 > narrow.0);
    assert_eq!(wide.1, narrow.1);
    assert_eq!(wide.2, 0);
    assert_eq!(r.production_accessible_matter(depot_uid), Some(store_before));
    let active = r.rail_depot_progress(depot_uid).unwrap();
    assert_eq!(active, (0, wide.1, 0, wide.0));
    // Here the default UI uses 3 slots, but this explicit order uses 2.
    let mut snapshot = super::published_frame::PublishedSimFrame::new();
    r.export_published_frame(&mut snapshot);
    let mut replica = r.fork_for_worker().expect("restore pending modular order");
    replica.set_replica_mode(true);
    replica.apply_published_frame(&mut snapshot);
    assert_eq!(replica.rail_depot_progress(depot_uid), Some(active));
    assert_eq!(replica.rail_depot_options(depot_uid), r.rail_depot_options(depot_uid));
    let haul = r.mining.as_mut().unwrap().haul.take().unwrap();
    let pending = r.rails.as_ref().unwrap().depots[0].queue[0].clone();
    let previous_roster = r.units.len();
    r.rails.as_mut().unwrap().depots[0].queue[0].ticks_left = 1;
    assert_eq!(r.production_quote(depot_uid, RangeUnitKind::RailDeck), None);
    assert_eq!(r.execute_command(Command::QueueRailCar {
        depot: depot_uid, kind: RangeUnitKind::RailWagon, lanes_w: 1, len_slots: 2, train: None,
    }), Outcome::Rejected);
    r.step_rail_depots();
    assert_eq!(r.units.len(), previous_roster, "delivery without a paying store");
    assert_eq!(r.rails.as_ref().unwrap().depots[0].queue.len(), 1);
    assert_eq!(r.matter.economy.ledger.held(store), store_before);
    r.rails.as_mut().unwrap().depots[0].queue[0] = pending;
    r.mining.as_mut().unwrap().haul = Some(haul);
    // Direct Command::Produce on a RailDepot must be rejected (prevents off-track car spawns).
    assert_eq!(
        r.execute_command(Command::Produce {
            actor: depot_uid,
            kind: RangeUnitKind::RailLoco,
        }),
        Outcome::Rejected
    );
    r.rails.as_mut().unwrap().depots[0].queue[0].ticks_left = 3;

    for _ in 0..8 {
        r.step();
    }

    let wagon_after = r.matter.economy.ledger.held(wagon_cid);
    assert!(
        wagon_after < wagon_before,
        "RailLoader must unload wagon ore into allied store"
    );
    let spawned_tid = r
        .rails
        .as_ref()
        .unwrap()
        .trains
        .iter()
        .flatten()
        .find(|t| t.id != tid)
        .expect("RailDepot must assemble and spawn queued 2-lane RailDeck car")
        .id;
    let car = r.rails.as_ref().unwrap().trains[usize::from(spawned_tid)].as_ref().unwrap().cars[0].unit_id;
    let cid = r.matter.body_of(car).unwrap();
    assert_eq!(r.matter.economy.ledger.held(cid), wide.0);
    assert_eq!(wide.0, r.matter.template_matter(&r.units[car]));
    assert_ne!(
        r.matter.economy.ledger.held(store),
        store_before,
        "conserved store must reflect depot payment & loader refining"
    );

    // The other train is stopped on the same edge, but at the loader 20 m
    // away. Only the consist in reach may receive this depot's car.
    let net = r.rails.as_ref().unwrap();
    let bay = &net.depots[0];
    assert!(!net.at_bay(net.trains[usize::from(tid)].as_ref().unwrap(), bay.allied, bay.edge, bay.s));
    let live = r.rail_depot_options(depot_uid).unwrap();
    assert_eq!(live.1[0], Some(spawned_tid));
    let published = net.publish(&r.matter.economy.ledger);
    assert_eq!(live, (published.depots[0].lanes, published.depots[0].parked));
    assert_eq!(&published.tuning, r.rail_tuning());
    let mut lead = net.trains[usize::from(spawned_tid)].as_ref().unwrap().clone();
    lead.s = bay.s.add(Fx::from_int(net.tuning.loader_reach_cells));
    assert!(net.at_bay(&lead, bay.allied, bay.edge, bay.s));
    lead.s.0 += 1;
    assert!(!net.at_bay(&lead, bay.allied, bay.edge, bay.s));
    lead.s = bay.s;
    lead.vel = Fx(1);
    assert!(!net.at_bay(&lead, bay.allied, bay.edge, bay.s));

    // Coupling a 2nd car onto `spawned_tid` via `train: Some(spawned_tid)` must append to its consist!
    let cars_before = r.rails.as_ref().unwrap().trains[usize::from(spawned_tid)]
        .as_ref()
        .unwrap()
        .cars
        .len();
    assert_eq!(
        r.execute_command(Command::QueueRailCar {
            depot: depot_uid,
            kind: RangeUnitKind::RailLoco,
            lanes_w: 1,
            len_slots: 2,
            train: Some(spawned_tid),
        }),
        Outcome::Queued
    );
    r.rails.as_mut().unwrap().depots[0].queue[0].ticks_left = 2;
    for _ in 0..5 {
        r.step();
    }
    let cars_after = r.rails.as_ref().unwrap().trains[usize::from(spawned_tid)]
        .as_ref()
        .unwrap()
        .cars
        .len();
    assert_eq!(
        cars_after,
        cars_before + 1,
        "RailDepot order with target_train must couple directly onto the target consist"
    );

    // Occupied-bay retry must NOT leak ghost units into `r.units`!
    assert_eq!(
        r.execute_command(Command::QueueRailCar {
            depot: depot_uid,
            kind: RangeUnitKind::RailDeck,
            lanes_w: 3,
            len_slots: 2,
            train: None,
        }),
        Outcome::Queued
    );
    r.rails.as_mut().unwrap().depots[0].queue[0].ticks_left = 1;
    let units_before_blocked = r.units.len();
    for _ in 0..6 {
        r.step();
    }
    assert_eq!(
        r.units.len(),
        units_before_blocked,
        "occupied depot bay must not spawn ghost units while waiting for clearance"
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn level_crossing_yields_road_vehicle_and_consist_mass_rams_enemy() {
    let mut r = flat_rail_range(
        [1024, 128, 1024],
        Vec::new(),
        vec![
            // Allied tank approaching a level crossing at [420, 16, 400] from the north.
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [420, 16, 320],
                weapon: None,
            },
            // Enemy tank parked directly across the track downstream at [620, 16, 400].
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [620, 16, 400],
                weapon: None,
            },
        ],
    );
    let road_tank = 2usize;
    let enemy_tank = 3usize;

    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [880, 16, 400]], 1, true)
        .unwrap();
    assert_eq!(
        r.execute_command(Command::AddRailCrossing { edge: 0, s: 300 }),
        Outcome::Applied
    );

    // Spawn heavy 3-car train (loco + 2 ore wagons) and confirm its effective ram mass
    // equals the whole consist's summed mass (not just a single car!).
    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(180),
            1,
            &[
                (RangeUnitKind::RailLoco, 1, 2),
                (RangeUnitKind::RailWagon, 1, 2),
                (RangeUnitKind::RailWagon, 1, 2),
            ],
        )
        .unwrap();
    let loco_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[0]
        .unit_id;
    let loco_only_mass = r.units[loco_uid].motion.chassis.mass;
    let consist_mass = r.effective_contact_mass(loco_uid);
    assert!(
        consist_mass > loco_only_mass && consist_mass >= 150,
        "rail ram contact mass ({consist_mass}t) must sum full consist mass (> single loco {loco_only_mass}t)"
    );

    // Issue a REAL Move order to the road tank across the level crossing at [420, 400]!
    assert_eq!(
        r.execute_command(Command::Order {
            actor: road_tank,
            order: super::battle::Order::Move,
            destination: Some([420, 490]),
        }),
        Outcome::Applied
    );
    // Dispatch train across crossing (s=300) and into the enemy tank (s=500 -> x=620).
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 0,
            target_s: 700,
        }),
        Outcome::Applied
    );

    r.step(); // closes gate because train is within approach distance
    assert!(
        r.rails.as_ref().unwrap().crossings[0]
            .as_ref()
            .unwrap()
            .gate_closed,
        "approaching train must close LevelCrossing gate"
    );
    let mut yielded_before_track = true;
    let enemy_start_x = r.units[enemy_tank].motion.pos[0];
    let mut rammed = false;
    let mut crushed = false;
    for _ in 0..85 {
        r.step();
        let gate_closed = r.rails.as_ref().unwrap().crossings[0]
            .as_ref()
            .unwrap()
            .gate_closed;
        if gate_closed && r.units[road_tank].motion.pos[2].to_int_trunc() >= 390 {
            yielded_before_track = false;
        }
        if r.units[enemy_tank].motion.pos[0] > enemy_start_x.add(Fx::from_int(5))
            || !r.units[enemy_tank].status.alive
        {
            rammed = true;
        }
        if !r.units[enemy_tank].status.alive
            || !r.units[enemy_tank].removed.is_empty()
            || !r.units[enemy_tank].dents.is_empty()
        {
            crushed = true;
        }
    }
    assert!(
        yielded_before_track,
        "road vehicle on real Move order must stop short of closed level crossing"
    );
    assert!(rammed, "high-speed train consist must physically ram enemy tank off the track");
    assert!(
        crushed,
        "high-speed consist ram must deal real kinetic crush/dent damage to struck enemy hull"
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn rail_untrusted_envelope99_and_rejected_build_determinism() {
    let mut r = flat_rail_range([512, 96, 512], Vec::new(), Vec::new());
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let hash_before = r.state_hash();

    // Rejected BuildRail (steep/too-short/out-of-bounds) must NOT leave empty Some(rails)!
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[100, 16, 100], [105, 16, 100], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Rejected
    );
    assert!(
        r.rails.is_none(),
        "rejected BuildRail must leave self.rails == None"
    );
    assert_eq!(r.state_hash(), hash_before);
    let snap_clean = r.snapshot();
    let restored_clean = BlastRange::restore(cfg.clone(), &snap_clean).unwrap();
    assert_eq!(restored_clean.state_hash(), hash_before);

    // Build a valid 1-lane rail so we get a genuine envelope 99 snapshot to fuzz.
    r.add_prebuilt_rail_for_test(&[[80, 16, 256], [420, 16, 256]], 1, true)
        .unwrap();
    let snap = r.snapshot();
    assert!(BlastRange::restore(cfg.clone(), &snap).is_some());

    // Inspect the genuine rail payload at its wire offset. Appending bytes
    // to the end of a non-rail world would only check trailing data.
    let at = super::snapshot_payload_offset(&snap);
    let read = |i: usize| u32::from_le_bytes(snap[i..i + 4].try_into().unwrap());
    assert_eq!(read(at), super::rail::ENVELOPE_TAG);
    assert_eq!(read(at + 4), 2);
    let mut nodes = at + 10; // tag, format version and next block
    for _ in 0..2 {
        nodes += match snap[nodes] {
            0 => 1,
            1 => 5,
            flag => panic!("unexpected escrow flag {flag}"),
        };
    }
    assert_eq!(read(nodes), 2);
    let first = nodes + 4;
    assert_eq!(snap[first], 1); // first node is occupied
    let lanes = first + 1 + 3 * 4 + 3 * 8; // present, position, tangent
    assert_eq!(snap[lanes], 1);
    for end in [at + 4, nodes + 3, lanes, snap.len() - 8] {
        assert!(BlastRange::restore(cfg.clone(), &snap[..end]).is_none());
    }
    // This fixture has no depot orders or detached bodies. The old wire
    // layout ends immediately before the v2 custom body count. Derive
    // its boundary from the actual envelope, preserving the world suffix.
    let mut rail = fx::blob::Blob::new();
    r.rails.as_ref().unwrap().save_envelope(
        &mut rail, &r.dynamic_spans, &r.owned_shield_records(), &r.custom_rail_body_records(),
    );
    let end = at + rail.v.len();
    assert_eq!(&snap[at..end], rail.v.as_slice());
    assert_eq!(read(end - 4), 0);
    let mut legacy = snap.clone();
    legacy[at + 4..at + 8].copy_from_slice(&1u32.to_le_bytes());
    legacy.drain(end - 4..end);
    assert_eq!(BlastRange::restore(cfg.clone(), &legacy).unwrap().snapshot(), snap);
    let mut bodies = snap.clone();
    bodies[end - 4..end].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(BlastRange::restore(cfg.clone(), &bodies).is_none());
    for unsupported in [0u32, 3, u32::MAX] {
        let mut version = snap.clone();
        version[at + 4..at + 8].copy_from_slice(&unsupported.to_le_bytes());
        assert!(BlastRange::restore(cfg.clone(), &version).is_none());
    }
    let mut count = snap.clone();
    count[nodes..nodes + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(BlastRange::restore(cfg.clone(), &count).is_none());
    for width in [0, modding::rail::MAX_RAIL_LANES + 1] {
        let mut bad = snap.clone();
        bad[lanes] = width;
        assert!(BlastRange::restore(cfg.clone(), &bad).is_none());
    }
}

#[test]
fn rail_append_after_arrival_starts_the_shuttle_and_survives_restore() {
    use super::rail::{Train, WaitMode};

    fn train(r: &BlastRange, id: u16) -> &Train {
        r.rails.as_ref().unwrap().trains[usize::from(id)].as_ref().unwrap()
    }

    let mut r = flat_rail_range([608, 128, 512], vec![], vec![]);
    let edge = r.add_prebuilt_rail_for_test(&[[100, 16, 256], [508, 16, 256]], 1, true).unwrap();
    let id = r.spawn_rail_train_at(
        true, 1, edge, Fx::from_int(280), 1, &[(RangeUnitKind::RailLoco, 1, 2)],
    ).unwrap();
    let single = Command::DispatchTrain { train: id, target_edge: edge, target_s: 320 };
    assert_eq!(r.execute_command(single), Outcome::Applied);
    for _ in 0..80 {
        r.step();
        if train(&r, id).state == TrainState::Idle {
            break;
        }
    }
    let t = train(&r, id);
    assert_eq!((t.state, t.s), (TrainState::Idle, Fx::from_int(320)));
    assert_eq!(t.schedule[0].wait_mode, WaitMode::HoldPosition);
    assert_eq!(t.dwell_ticks, 0);
    // Leave the one-shot order parked longer than a normal timed stop.
    for _ in 0..45 {
        r.step_rails(&mut [], &mut Vec::new());
    }
    assert_eq!(train(&r, id).s, Fx::from_int(320));
    assert_eq!(r.execute_command(Command::AppendRailStop {
        train: id, edge, s: 150, action: 0,
    }), Outcome::Applied);
    assert_eq!(train(&r, id).dwell_ticks, 40);
    for _ in 0..39 {
        r.step_rails(&mut [], &mut Vec::new());
    }
    let t = train(&r, id);
    assert_eq!((t.dwell_ticks, t.stop_cursor, t.state), (1, 0, TrainState::Idle));
    let mut copy = BlastRange::restore(r.config.clone(), &r.snapshot()).unwrap();
    assert_eq!(copy.state_hash(), r.state_hash());
    r.step();
    copy.step();
    assert_eq!(copy.state_hash(), r.state_hash());
    let t = train(&r, id);
    assert_eq!((t.dwell_ticks, t.stop_cursor, t.state), (0, 1, TrainState::Moving));
    assert_eq!(t.dir, -1);

    // A return trip must re-arm the same timer. Replacing it with a single
    // dispatch must discard that timer and the rest of the old schedule.
    for _ in 0..200 {
        r.step_rails(&mut [], &mut Vec::new());
        if train(&r, id).stop_cursor == 0 && train(&r, id).dwell_ticks > 0 {
            break;
        }
    }
    let t = train(&r, id);
    assert_eq!((t.stop_cursor, t.s, t.dwell_ticks), (0, Fx::from_int(320), 40));
    assert_eq!(r.execute_command(single), Outcome::Applied);
    let t = train(&r, id);
    assert_eq!((t.schedule.len(), t.dwell_ticks), (1, 0));
    assert_eq!(t.schedule[0].wait_mode, WaitMode::HoldPosition);
}

#[test]
fn rail_timed_departure_retries_after_repair_and_respects_occupied_switch_and_loading() {
    use super::rail::SectionState;

    let mut r = flat_rail_range([896, 128, 512], vec![], vec![]);
    let a = r.add_prebuilt_rail_for_test(&[[100, 16, 256], [440, 16, 256]], 1, true).unwrap();
    let b = r.add_prebuilt_rail_for_test(&[[440, 16, 256], [780, 16, 256]], 1, true).unwrap();
    let id = r.spawn_rail_train_at(
        true, 1, a, Fx::from_int(280), 1,
        &[(RangeUnitKind::RailLoco, 1, 2), (RangeUnitKind::RailWagon, 1, 2)],
    ).unwrap();
    let i = usize::from(id);
    let home = Command::DispatchTrain { train: id, target_edge: a, target_s: 280 };
    assert_eq!(r.execute_command(home), Outcome::Applied);
    r.step_rails(&mut [], &mut Vec::new());
    assert_eq!(r.execute_command(Command::AppendRailStop {
        train: id, edge: b, s: 300, action: 1,
    }), Outcome::Applied);
    let net = r.rails.as_mut().unwrap();
    let sid = net.edges[usize::from(b)].as_ref().unwrap().sections[0] as usize;
    net.sections[sid].as_mut().unwrap().state = SectionState::Broken;
    for _ in 0..40 {
        r.step_rails(&mut [], &mut Vec::new());
    }
    let net = r.rails.as_mut().unwrap();
    let t = net.trains[i].as_ref().unwrap();
    assert_eq!((t.state, t.stop_cursor, t.dwell_ticks), (TrainState::Idle, 0, 40));
    net.sections[sid].as_mut().unwrap().state = SectionState::Operational;

    // A return order must not turn a train around while its tail still
    // occupies the previous edge, or overwrite the valid load order.
    for _ in 0..180 {
        r.step_rail_signals();
        r.step_rails(&mut [], &mut Vec::new());
        if r.rails.as_ref().unwrap().trains[i].as_ref().unwrap().edge == b {
            break;
        }
    }
    let t = r.rails.as_ref().unwrap().trains[i].as_ref().unwrap();
    assert_eq!(t.edge, b);
    assert!(!t.trail.is_empty());
    assert_eq!(r.execute_command(home), Outcome::Rejected);
    for _ in 0..180 {
        r.step_rail_signals();
        r.step_rails(&mut [], &mut Vec::new());
    }
    let t = r.rails.as_ref().unwrap().trains[i].as_ref().unwrap();
    assert_eq!((t.state, t.stop_cursor, t.dwell_ticks), (TrainState::Loading, 1, 0));
    assert_eq!(t.s, Fx::from_int(300));
}

#[test]
fn rail_reversal_switch_steering_and_trail_deadlock_freedom() {
    let mut r = flat_rail_range([1024, 96, 1024], Vec::new(), Vec::new());
    // Y-junction at [500, 16, 400]:
    // edge 0: [120,16,400] -> [500,16,400]
    // edge 1: [500,16,400] -> [840,16,400]
    // edge 2: [500,16,400] -> [500,16,760]
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [500, 16, 400]], 1, true)
        .unwrap();
    r.add_prebuilt_rail_for_test(&[[500, 16, 400], [840, 16, 400]], 1, true)
        .unwrap();
    r.add_prebuilt_rail_for_test(&[[500, 16, 400], [500, 16, 760]], 1, true)
        .unwrap();

    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(220),
            1,
            &[(RangeUnitKind::RailLoco, 1, 2), (RangeUnitKind::RailWagon, 1, 2)],
        )
        .unwrap();
    let car0 = r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap().cars[0].unit_id;
    let car1 = r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap().cars[1].unit_id;

    // 1. Forward dispatch across junction onto edge 1 far enough (`s = 310 > 268` consist len) to clear edge 0.
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 1,
            target_s: 310,
        }),
        Outcome::Applied
    );
    for _ in 0..105 {
        r.step();
    }
    assert_eq!(r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap().edge, 1);

    // Verify edge 0 block reservations were released once cleared (no trail deadlock!).
    let edge0 = r.rails.as_ref().unwrap().edges[0].as_ref().unwrap();
    assert!(
        edge0.lane_reservations.iter().all(|r| r.is_none()),
        "cleared edge 0 must release block signal reservations"
    );

    // 2. Reverse the 2-car train BACK onto edge 0 — verify zero teleport on first tick!
    let pos0_before = r.units[car0].motion.pos;
    let pos1_before = r.units[car1].motion.pos;
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 0,
            target_s: 160,
        }),
        Outcome::Applied
    );
    let t = r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap();
    assert_eq!((t.dir, t.cars[0].unit_id), (-1, car1));
    assert_eq!(t.route.len(), 2, "no extra trip to the bumper on edge 1");
    assert_eq!((t.route[0].edge, t.route[1].edge), (1, 0));
    r.step();
    let dx0 = (r.units[car0].motion.pos[0].to_int_trunc() - pos0_before[0].to_int_trunc()).abs();
    let dx1 = (r.units[car1].motion.pos[0].to_int_trunc() - pos1_before[0].to_int_trunc()).abs();
    assert!(
        dx0 <= 20 && dx1 <= 20,
        "reversing a multi-car consist must never teleport cars (dx0={dx0}, dx1={dx1})"
    );

    for _ in 0..120 {
        r.step();
    }
    assert_eq!(
        r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap().edge,
        0,
        "reversed train must traverse junction back onto edge 0 without deadlocking"
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn rail_bridge_pier_collapse_breaks_section_and_derails_train() {
    // Raise west/east plateaus to y=32 and leave a deep central gorge (x=340..620 at y=16).
    let west_plateau = RangeBlock {
        min: [100, 16, 340],
        max: [340, 32, 460],
        material: 6,
    };
    let east_plateau = RangeBlock {
        min: [620, 16, 340],
        max: [860, 32, 460],
        material: 6,
    };
    let mut r = flat_rail_range([1024, 112, 1024], vec![west_plateau, east_plateau], Vec::new());

    r.add_prebuilt_rail_for_test(&[[140, 32, 400], [820, 32, 400]], 1, true)
        .unwrap();

    let has_bridge = r
        .rails
        .as_ref()
        .unwrap()
        .sections
        .iter()
        .flatten()
        .any(|s| s.kind == SectionKind::Bridge);
    assert!(has_bridge, "elevated track across gorge must classify as SectionKind::Bridge");
    assert!(
        !r.dynamic_spans.is_empty(),
        "prebuilt bridge must register a DynamicSpan for structural pier collapse"
    );

    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(100),
            1,
            &[(RangeUnitKind::RailLoco, 1, 2)],
        )
        .unwrap();
    assert_eq!(
        r.execute_command(Command::DispatchTrain {
            train: tid,
            target_edge: 0,
            target_s: 620,
        }),
        Outcome::Applied
    );
    for _ in 0..20 {
        r.step();
    }

    // Demolish the entire bridge span deck & piers mid-gorge (x=360..600) and notify world_changed.
    for z in 376..=424 {
        for y in 16..=34 {
            for x in 360..=600 {
                r.world.queue_dig(x, y, z);
            }
        }
    }
    r.world.flush();
    r.world_changed.columns((360..=600).flat_map(|x| (376..=424).map(move |z| [x, z])));

    let mut derailed = false;
    for _ in 0..60 {
        r.step();
        if r.rails.as_ref().unwrap().trains[usize::from(tid)]
            .as_ref()
            .unwrap()
            .state
            == TrainState::DerailSettled
        {
            derailed = true;
            break;
        }
    }
    assert!(derailed, "train running onto collapsed bridge span must derail");
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn rail_blank_caps_each_fraction_at_the_last_iu_and_leaves_the_rest_in_cargo() {
    use crate::matter::{Kind, Ledger, Sink};
    use modding::range::strata::{MAT_ORE_ENERGY, MAT_ORE_RICH};
    let mut r = flat_rail_range([512, 128, 512], vec![], vec![]);
    let m = r.mining.as_mut().unwrap();
    let data = m.data().clone();
    let bank = data.bank.unwrap();
    let mut ledger = Ledger::new();
    let cargo = ledger.create(Kind::Hauler, 0, u64::MAX);
    let blank = ledger.create(Kind::Body, 0, u64::MAX);
    let mut input = 0;
    for mat in [None, Some(MAT_ORE_RICH), Some(MAT_ORE_ENERGY)] {
        let n = 20_000;
        ledger.generate(cargo, n);
        input += n;
        if let Some(mat) = mat {
            assert!(data.has_custom_conversion(mat));
            m.regions.record_mined_raw(cargo, mat, n, &data);
        }
    }
    let mass = |n: u64, d: u64| 20_000 * n / d;
    let ordinary = mass(bank.refine_num, bank.refine_den);
    let (n,d,_) = data.conversion_for(MAT_ORE_RICH).unwrap();
    let first = ordinary + mass(n,d) + 7;
    // The target exceeds the yield from two fractions. Fit only seven
    // refined IU from the third; the final tick below needs one more IU.
    let mut prior = 0;
    for bill in [first, 1, 0] {
        let before = ledger.held(cargo);
        let (raw, paid) = m.regions.refine_for_order(
            &mut ledger, &data, bank, cargo, blank, 0, u64::MAX, Some(bill),
        );
        assert_eq!(paid, bill);
        assert_eq!(raw, before - ledger.held(cargo));
        if bill == 0 { assert_eq!(raw, 0); }
        prior += paid;
        assert_eq!(ledger.held(blank), prior);
        assert_eq!(ledger.held(cargo) + prior + ledger.sunk(Sink::RefiningLoss), input);
        assert!(ledger.balanced());
    }
    assert!(ledger.held(cargo) > 0);
}

#[test]
fn rail_crawler_loader_wagon_logistics_and_mounted_artillery_and_factory() {
    let mut r = flat_rail_range(
        [1024, 96, 1024],
        Vec::new(),
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Crawler,
                allied: true,
                at: [320, 16, 290],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::RailLoader,
                allied: true,
                at: [320, 16, 400],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::RailFieldFactory,
                allied: true,
                at: [220, 16, 160],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::PowerPlantT1,
                allied: true,
                at: [420, 16, 160],
                weapon: None,
            },
        ],
    );
    let crawler_uid = 2usize;
    let loader_uid = 3usize;
    let factory_uid = 4usize;
    let plant_uid = 5usize;

    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [820, 16, 400]], 4, true)
        .unwrap();
    // RailLoader was auto-registered as LoadToTrain by BuildRail!
    assert_eq!(r.rails.as_ref().unwrap().loaders.len(), 1);
    assert_eq!(r.rails.as_ref().unwrap().loaders[0].unit_id, loader_uid);

    // Fill Crawler tank and order it to unload directly into the RailLoader!
    let crawler_tank = r.mining.as_ref().unwrap().tank(crawler_uid).expect("crawler tank");
    r.matter.economy.ledger.generate(crawler_tank, 30_000_000);
    assert_eq!(
        r.execute_command(Command::UnloadCrawler {
            actor: crawler_uid,
            dock: Some(loader_uid),
        }),
        Outcome::Applied
    );

    // Spawn 3-lane consist right under loader: loco + wide 3x3 deck (carrying factory + plant) + empty wagon.
    let tid = r
        .spawn_rail_train_at(
            true,
            4,
            0,
            Fx::from_int(260),
            1,
            &[
                (RangeUnitKind::RailLoco, 1, 2),
                (RangeUnitKind::RailDeck, 4, 3),
                (RangeUnitKind::RailWagon, 1, 2),
            ],
        )
        .unwrap();
    let deck_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap().cars[1].unit_id;
    let wagon_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap().cars[2].unit_id;

    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: factory_uid,
            offset: [0, 16, -23],
            yaw: 0,
        }),
        Outcome::Applied
    );
    // Different anchors can still overlap. The mouse picker uses
    // this same test and must find a supported alternative.
    for offset in [[0, 16, 0], [0, 1, 50], [0, 16, 77]] {
        assert_eq!(
            r.execute_command(Command::MountOnRailDeck {
                deck: deck_uid,
                building: plant_uid,
                offset,
                yaw: 0,
            }),
            Outcome::Rejected
        );
    }
    let suggested = r.rail_deck_slot(deck_uid, plant_uid, 0).unwrap();
    assert!(suggested[2] >= 47 || suggested[0].unsigned_abs() >= 70);
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: plant_uid,
            offset: [0, 16, 50],
            yaw: 0,
        }),
        Outcome::Applied
    );

    // A surviving generator on this deck is sufficient even with zero grid power.
    let power = r.economic_power.replace((r.tick, vec![None; r.units.len()]));
    assert_eq!(r.rail_traction_issue(tid), None);
    r.units[plant_uid].status.alive = false;
    assert_eq!(r.rail_traction_issue(tid), Some(super::rail::RailTractionIssue::Power));
    r.units[plant_uid].status.alive = true;
    r.economic_power = power;

    // Check in with a complete but soon-to-be outdated local train.
    let mut client = r.fork_for_worker().expect("copy the mounted consist");
    client.set_replica_mode(true);
    assert!(client.rails.is_none());
    assert!(client.published_rail.is_some());
    assert_eq!(client.rail_wagon_cargo(wagon_uid), r.rail_wagon_cargo(wagon_uid));

    // Step so Crawler unloads into RailLoader buffer -> RailLoader fills RailWagon!
    for _ in 0..35 {
        r.step();
    }
    let (wagon_held, _) = r.tank_fill(wagon_uid).expect("wagon cargo");
    let bank = r.mining.as_ref().unwrap().haul.as_ref().unwrap().bank;
    let converted = |raw: u64| raw * bank.refine_num / bank.refine_den;
    let wagon_ready = converted(wagon_held);
    assert!(wagon_ready > 0 && wagon_ready < wagon_held);
    assert!(
        wagon_held > 0,
        "Crawler -> RailLoader (LoadToTrain) -> RailWagon must transfer conserved ore into wagon"
    );

    let mut frame = super::published_frame::PublishedSimFrame::new();
    let store = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    r.matter.economy.ledger.generate(store, 90_000_000);
    assert!(r.matter.economy.ledger.held(store) > 0);
    r.export_published_frame(&mut frame);
    client.apply_published_frame(&mut frame);
    assert!(client.rails.is_none() && client.published_rail.is_some());
    for view in [&r, &client] {
        assert!(view.is_mounted_on_rail(factory_uid));
        assert!(view.is_rail_bound(wagon_uid));
        assert_eq!(view.rail_deck_layout(wagon_uid), None);
        let height = r.rails.as_ref().unwrap().tuning.deck_height_cells;
        assert_eq!(
            view.rail_deck_layout(deck_uid),
            Some((height, vec![[0, -23], [0, 50]]))
        );
        assert_eq!(view.production_accessible_matter(factory_uid), Some(wagon_ready));
    }

    // Now empty the global store. The available amount stays unchanged.
    let store_held = r.matter.economy.ledger.held(store);
    if store_held > 0 {
        r.matter.economy.ledger.sink(store, store_held, crate::matter::Sink::RefiningLoss);
    }
    assert_eq!(r.matter.economy.ledger.held(store), 0);

    assert_eq!(r.production_accessible_matter(factory_uid), Some(wagon_ready));
    // Queue a Tank on the mounted RailFieldFactory — must pay from onboard RailWagon!
    assert_eq!(
        r.execute_command(Command::Produce {
            actor: factory_uid,
            kind: RangeUnitKind::Tank,
        }),
        Outcome::Applied
    );
    let wagon_before_prod = r.tank_fill(wagon_uid).unwrap().0;
    for _ in 0..25 {
        r.step();
    }
    let wagon_after_prod = r.tank_fill(wagon_uid).unwrap().0;
    assert!(
        wagon_after_prod < wagon_before_prod,
        "mounted RailFieldFactory must draw construction matter from onboard RailWagon when global store is empty"
    );
    r.export_published_frame(&mut frame);
    client.apply_published_frame(&mut frame);
    assert_eq!(client.production_accessible_matter(factory_uid), Some(converted(wagon_after_prod)));
    assert!(r.matter.economy.ledger.balanced());

    // A neighbouring freight line is part of the factory supply only while
    // parked. Check the real ledger and a client which has no local railway.
    let spur = r.add_prebuilt_rail_for_test(&[[120, 16, 580], [820, 16, 580]], 1, true).unwrap();
    let supply = r.spawn_rail_train_at(true, 1, spur, Fx::from_int(260), 1, &[
        (RangeUnitKind::RailLoco, 1, 2),
        (RangeUnitKind::RailWagon, 1, 2),
    ]).unwrap();
    let slot = usize::from(supply);
    let extra = r.rails.as_ref().unwrap().trains[slot].as_ref().unwrap().cars[1].cargo.unwrap();
    r.matter.economy.ledger.generate(extra, 3_728);
    let limit = r.rail_tuning().transfer_speed_cells_s;
    for (speed, available) in [(0, 3_728), (limit + 1, 0), (-(limit + 1), 0), (limit, 3_728)] {
        r.rails.as_mut().unwrap().trains[slot].as_mut().unwrap().vel = Fx::from_int(speed);
        r.export_published_frame(&mut frame);
        client.apply_published_frame(&mut frame);
        for view in [&r, &client] {
            assert_eq!(view.production_accessible_matter(factory_uid), Some(converted(wagon_after_prod) + converted(available)));
        }
    }
    assert_eq!(r.matter.economy.ledger.held(extra), 3_728);
    assert!(r.matter.economy.ledger.balanced());

    // The host and the adjacent consist still have ore. Neither is
    // accessible in the tick when the host loses its supporting deck.
    r.rails.as_mut().unwrap().trains[usize::from(tid)].as_mut().unwrap().state =
        TrainState::Derailing;
    r.export_published_frame(&mut frame);
    client.apply_published_frame(&mut frame);
    for view in [&r, &client] {
        assert!(view.is_mounted_on_rail(factory_uid));
        assert!(view.rail_factory_disabled(factory_uid));
        assert_eq!(view.production_accessible_matter(factory_uid), Some(0));
    }
    let before = r.tank_fill(wagon_uid);
    r.production_phase();
    assert_eq!(r.tank_fill(wagon_uid), before);
    assert_eq!(r.matter.economy.ledger.held(extra), 3_728);
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn rail_clearance_matches_quarry_reads_after_snapshot_and_publication() {
    use super::economy::mining_region::{DeliveryTarget, MiningMode};
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let mut r = flat_rail_range([768, 128, 768], Vec::new(), Vec::new());
    r.set_physics_workers(1);
    r.set_navigation_workers(1);
    let at = |r: &BlastRange| r.survey_geology_disc([352, 372], 19, 1);
    assert!(at(&r).total_raw_iu() > 0);
    let mut replica = BlastRange::restore(cfg.clone(), &r.snapshot()).unwrap();
    replica.set_replica_mode(true);
    // Issue a normal paid construction order during battle. The route
    // must protect the cut even before the first sleeper is laid.
    let before = r.world.mutation_epoch();
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[135, 16, 372], [587, 16, 372], [0, 0, 0]],
            count: 2,
            lanes: 3,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Applied
    );
    assert_eq!(r.world.mutation_epoch(), before);
    // The small disc is entirely inside the track's excavation clearance.
    // The larger quarry remains workable on either side of the mainline.
    assert_eq!(at(&r).columns, 0);
    assert!(r.survey_geology_disc([352, 201], 18, 1).total_raw_iu() > 0);
    assert_eq!(
        r.execute_command(Command::CreateMiningRegion {
            min: [252, 185],
            max: [467, 522],
            mode: MiningMode::Quarry,
            delivery: DeliveryTarget::Auto,
        }),
        Outcome::Applied
    );
    let snapshot = r.snapshot();
    let mut restored = BlastRange::restore(cfg, &snapshot).expect("rail and quarry envelopes");
    assert_eq!(r.mining_regions().len(), 1);
    assert_eq!(r.mining_regions(), restored.mining_regions());
    assert_eq!(r.state_hash(), restored.state_hash());
    let mut frame = super::published_frame::PublishedSimFrame::new();
    r.export_published_frame(&mut frame);
    replica.apply_published_frame(&mut frame);
    assert!(replica.published_rail.is_some());
    for view in [&restored, &replica] {
        assert_eq!(at(view).columns, 0);
        let guards = |r: &BlastRange| {
            r.survey_exclusions([252, 185], [467, 522])
                .collect::<Vec<_>>()
        };
        assert_eq!(guards(&r), guards(view));
        let sections = |v: &BlastRange, z| v.rail_sections_near(352, z).collect::<Vec<_>>();
        assert!(!sections(view, 372).is_empty());
        assert_eq!(sections(view, 372), sections(&r, 372));
        assert!(sections(view, 600).is_empty());
    }
    restored.set_physics_workers(1);
    restored.set_navigation_workers(1);
    for _ in 0..3 {
        r.step();
        restored.step();
        assert_eq!(r.state_hash(), restored.state_hash());
        assert!(r.matter.economy.ledger.balanced());
    }
}

#[test]
fn rail_rejected_authored_train_preserves_the_original_scene_on_reset() {
    use modding::rail::{RangeRailCrossing, RangeRailLine, RangeRailTrain};
    let mut r = flat_rail_range([512, 128, 512], vec![], vec![]);
    let saved = r.snapshot();
    let mut map = r.layout.as_ref().unwrap().clone();
    map.rails.push(RangeRailLine {
        waypoints: vec![[76,16,256],[410,16,256]],
        lanes: 2, allied: true, prebuilt: true,
    });
    let config = r.config;
    let validator = super::placement::Validator::default();
    map.rail_crossings.push(RangeRailCrossing { edge: 0, s: 430 });
    let err = r.reset_world(config, Some(map.clone()), &validator).unwrap_err();
    assert!(err.contains("rail crossing"), "{err}");
    assert_eq!(r.snapshot(), saved);

    map.rail_crossings.clear();
    map.rail_trains.push(RangeRailTrain {
        edge: 0, s: 200, lanes: 1, allied: true, dir: 1,
        cars: vec![(RangeUnitKind::RailLoco, 1, 2)],
        mounts: vec![],
    });
    let mut good = BlastRange::with_layout(config, map.clone()).unwrap();
    assert_eq!(good.rails.as_ref().unwrap().trains.iter().flatten().count(), 1);
    good.step();
    let copy = good.fork_for_worker().expect("restore without duplicating authored units");
    assert_eq!(good.units.len(), copy.units.len());
    assert_eq!(copy.state_hash(), good.state_hash());
    // Head is on track in all four cases. Include the gap between the
    // cars and check both directions on the 334-cell edge.
    map.rail_trains[0].cars.push((RangeUnitKind::RailBorer, 1, 2));
    let needed = 136 + modding::rail::RailTuning::stock().coupler_gap_cells + 132;
    for (dir, just_fits) in [(1, needed), (-1, 334 - needed)] {
        map.rail_trains[0].dir = dir;
        map.rail_trains[0].s = just_fits;
        BlastRange::with_layout(config, map.clone()).expect("tail flush with edge");
        map.rail_trains[0].s -= i32::from(dir);
        let err = r.reset_world(config, Some(map.clone()), &validator).unwrap_err();
        assert!(err.contains("tail outside track"), "{err}");
        assert_eq!(r.snapshot(), saved);
    }
    map.rail_trains[0].s = 431;
    let err = r.reset_world(config, Some(map), &validator).unwrap_err();
    assert!(err.contains("rail train"), "{err}");
    assert_eq!(r.snapshot(), saved);
}

// Check the actual bounds, including the safety margin around the loader.
fn frontline_spur_clearance(r: &BlastRange) -> usize {
    let net = r.rails.as_ref().unwrap();
    let t = net.trains[1].as_ref().unwrap();
    assert_eq!((t.edge, t.dir, t.cars.len()), (3, 1, 2));
    let branch = net.edges[usize::from(t.edge)].as_ref().unwrap();
    let start = net.nodes[usize::from(branch.a)].as_ref().unwrap().pos[0];
    let loader = net.loaders.iter().find(|l| l.edge == 1).unwrap().unit_id;
    let tail = t.cars.last().unwrap().unit_id;
    assert!(r.units[loader].bounds().1[0] < start);
    assert!(start < r.units[tail].bounds().0[0]);
    assert_eq!(branch.total_len.sub(t.s), Fx::from_int(24));
    tail
}

#[test]
fn rail_frontline_ron_scenario_loads_and_steps_cleanly() {
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-rail-frontline.ron"))
        .expect("data/range-rail-frontline.ron must parse and validate");
    let mut econ = modding::range_economy::RangeEconomy::stock();
    if let Some(b) = econ.balance.as_mut() {
        b.ai = None;
    }
    layout.economy = Some(econ);

    let mut r = BlastRange::with_layout(cfg.clone(), layout).expect("frontline scenario builds");
    r.start_battle().unwrap();
    let rails = r.rails.as_ref().expect("layout.rails initialized RailNetwork");
    assert_eq!(rails.edges.iter().flatten().count(), 4);
    assert_eq!(rails.depots.len(), 1);
    assert_eq!(rails.depots[0].lanes, 3);
    assert_eq!(
        rails.loaders.len(),
        2,
        "frontline scenario must register both base UnloadFromTrain and quarry LoadToTrain loaders"
    );
    assert!(
        rails.loaders.iter().any(|l| l.mode == LoaderMode::UnloadFromTrain)
            && rails.loaders.iter().any(|l| l.mode == LoaderMode::LoadToTrain),
        "frontline scenario must auto-configure base unload and quarry load modes"
    );
    assert!(
        rails.sections.iter().flatten().any(|s| s.kind == SectionKind::Trench),
        "frontline southern rock corridor must classify as SectionKind::Trench"
    );
    assert!(
        rails.sections.iter().flatten().any(|s| s.kind == SectionKind::Bridge),
        "frontline canyon mainline must classify as SectionKind::Bridge"
    );
    assert!(!r.dynamic_spans.is_empty(), "bridge span must register collapsible DynamicSpan");
    assert_eq!(rails.crossings.len(), 1, "frontline crossing must register");
    assert_eq!(rails.trains.iter().flatten().count(), 2, "armored frontline train + borer must spawn");
    frontline_spur_clearance(&r);
    let front_train = rails.trains[0].as_ref().expect("frontline armored train");
    assert_eq!(front_train.cars[1].mounted.len(), 2, "two turrets must mount onto 3x3 RailDeck");

    for _ in 0..20 {
        r.step();
        assert!(r.matter.economy.ledger.balanced());
    }
    let snap = r.snapshot();
    let mut last_stage = ("init", 0usize, None);
    let mut restored = BlastRange::restore_observed(cfg, &snap, |st, off, uid| {
        last_stage = (st, off, uid);
    })
    .unwrap_or_else(|| panic!("frontline snapshot restores (failed after stage {last_stage:?})"));
    assert_eq!(r.state_hash(), restored.state_hash());
    for _ in 0..10 {
        r.step();
        restored.step();
    }
    assert_eq!(r.state_hash(), restored.state_hash());
}

#[test]
fn rail_kupel_mount_auto_shield_loader_toggle_and_bridge_underpass() {
    // High twin plateaus (y = 56 -> 4.0 m clearance above y = 16 floor) spanning an open gorge
    // so a ground Tank can drive cleanly UNDERNEATH the elevated rail bridge!
    let west = RangeBlock {
        min: [80, 16, 340],
        max: [320, 56, 460],
        material: 6,
    };
    let east = RangeBlock {
        min: [640, 16, 340],
        max: [880, 56, 460],
        material: 6,
    };
    let mut r = flat_rail_range(
        [1024, 160, 1024],
        vec![west, east],
        vec![
            // Base-adjacent RailLoader (within 260 cells of allied Base at [100, 16, 100]) -> auto UnloadFromTrain!
            RangeUnitDef {
                kind: RangeUnitKind::RailLoader,
                allied: true,
                at: [240, 16, 220],
                weapon: None,
            },
            // Shield generator module to mount onto a wide RailDeck (within loading reach).
            RangeUnitDef {
                kind: RangeUnitKind::KupelT4,
                allied: true,
                at: [380, 16, 120],
                weapon: None,
            },
            // Ground tank north of the high rail bridge (at x = 480, z = 280), ordered to drive UNDER it to z = 540!
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [480, 16, 280],
                weapon: None,
            },
        ],
    );
    let loader_uid = 2usize;
    let kupel_uid = 3usize;
    let under_tank = 4usize;

    // 1. Build a surface line past the base-adjacent loader -> auto-registers as `UnloadFromTrain`!
    r.add_prebuilt_rail_for_test(&[[140, 16, 220], [520, 16, 220]], 3, true)
        .unwrap();
    assert_eq!(
        r.rails.as_ref().unwrap().loaders[0].mode,
        LoaderMode::UnloadFromTrain,
        "RailLoader built beside allied Base must auto-register as UnloadFromTrain"
    );

    // Toggle loader mode via Command::ToggleRailLoaderMode -> LoadToTrain and back!
    assert_eq!(
        r.execute_command(Command::ToggleRailLoaderMode { loader: loader_uid }),
        Outcome::Applied
    );
    assert_eq!(
        r.rails.as_ref().unwrap().loaders[0].mode,
        LoaderMode::LoadToTrain
    );
    assert_eq!(
        r.execute_command(Command::ToggleRailLoaderMode { loader: loader_uid }),
        Outcome::Applied
    );
    assert_eq!(
        r.rails.as_ref().unwrap().loaders[0].mode,
        LoaderMode::UnloadFromTrain
    );

    // 2. Mount `KupelT4` onto a 3-lane RailDeck -> MUST auto-spawn a moving one-way `RangeShield`!
    let tid = r
        .spawn_rail_train_at(
            true,
            3,
            0,
            Fx::from_int(300),
            1,
            &[(RangeUnitKind::RailLoco, 1, 2), (RangeUnitKind::RailDeck, 3, 2)],
        )
        .unwrap();
    let deck_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[1]
        .unit_id;
    let shields_before = r.shields.len();
    let mount = |offset| Command::MountOnRailDeck {
        deck: deck_uid,
        building: kupel_uid,
        offset,
        yaw: 0,
    };
    // A malformed order must not create a mount, shield, or partial payment.
    let height = r.units[kupel_uid].motion.pos[1];
    let standing = r.units[deck_uid].motion.pos[1];
    r.units[kupel_uid].motion.pos[1] = standing.add(Fx::from_int(129));
    assert_eq!(r.execute_command(mount([0, 16, 0])), Outcome::Rejected);
    r.units[kupel_uid].motion.pos[1] = height;
    assert!(r.rail_deck_slot(deck_uid, kupel_uid, fx::angle::FULL / 8).is_none());
    assert_eq!(r.execute_command(mount([i32::MIN, 0, 0])), Outcome::Rejected);
    assert_eq!(r.execute_command(mount([0, 0, i32::MIN])), Outcome::Rejected);
    let at = usize::from(tid);
    let speed = Fx::from_int(r.rails.as_ref().unwrap().tuning.transfer_speed_cells_s);
    let set_speed = |r: &mut BlastRange, v: Fx| {
        r.rails.as_mut().unwrap().trains[at].as_mut().unwrap().vel = v;
    };
    set_speed(&mut r, Fx(speed.0 + 1));
    assert!(r.rail_deck_layout(deck_uid).is_none());
    let frame = r.rails.as_ref().unwrap().publish(&r.matter.economy.ledger);
    assert!(!frame.trains.iter().find(|t| t.id == tid).unwrap().can_transfer);
    assert_eq!(r.execute_command(mount([0, 16, 0])), Outcome::Rejected);
    assert_eq!(r.shields.len(), shields_before);
    set_speed(&mut r, speed);
    assert!(r.rail_deck_layout(deck_uid).is_some());
    set_speed(&mut r, Fx::ZERO);
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: kupel_uid,
            offset: [0, 16, 0],
            yaw: 0,
        }),
        Outcome::Applied
    );
    assert_eq!(
        r.shields.len(),
        shields_before + 1,
        "mounting KupelT4 onto a RailDeck must auto-activate a moving one-way RangeShield"
    );
    let sh_idx = r.shields.len() - 1;
    assert_eq!(r.shields[sh_idx].owner_unit, Some(kupel_uid));
    assert_eq!(r.shields[sh_idx].allied, Some(true));
    let sc = r.shields[sh_idx].at;
    let outside = [sc[0] + 150, sc[1], sc[2]];
    assert_eq!(r.dome_crossed_for(sc, outside, Some(true)), None);
    assert_eq!(r.dome_crossed_for(outside, sc, Some(false)), Some(sh_idx));

    // 3. Build high elevated rail bridge (y = 56) over the gorge and drive `under_tank` underneath it!
    r.add_prebuilt_rail_for_test(&[[120, 56, 400], [840, 56, 400]], 1, true)
        .unwrap();
    assert_eq!(
        r.execute_command(Command::Order {
            actor: under_tank,
            order: super::battle::Order::Move,
            destination: Some([480, 540]),
        }),
        Outcome::Applied
    );
    for _ in 0..40 {
        r.step();
    }
    // Mid-underpass snapshot/restore MUST be bit-exact (re-syncs `underpass_ref` + `Hunt`!)
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let snap_mid = r.snapshot();
    let mut restored_mid = BlastRange::restore(cfg, &snap_mid).expect("underpass snapshot restores");
    assert_eq!(r.state_hash(), restored_mid.state_hash());
    for _ in 0..110 {
        r.step();
        restored_mid.step();
    }
    assert_eq!(
        r.state_hash(),
        restored_mid.state_hash(),
        "mid-underpass save/restore must stay bit-exact across remaining steps"
    );
    let tank_pos = r.units[under_tank].motion.pos;
    assert!(
        tank_pos[2].to_int_trunc() >= 450,
        "ground tank must drive cleanly UNDERNEATH the high rail bridge (got z={})",
        tank_pos[2].to_int_trunc()
    );
    assert!(
        tank_pos[1].to_int_trunc() < 30,
        "tank driving under rail bridge must stay on the y=16 gorge floor, not climb onto y=56 deck (got y={})",
        tank_pos[1].to_int_trunc()
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn rail_review_fixes_security_tunnel_rock_check_depot_cancel_and_loader_haul_restore() {
    let solid_mountain = RangeBlock {
        min: [400, 16, 620],
        max: [720, 88, 800],
        material: 6,
    };
    let mut r = flat_rail_range(
        [1024, 256, 1024],
        vec![solid_mountain],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::RailDepot,
                allied: true,
                at: [300, 16, 400],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::RailLoader,
                allied: true,
                at: [520, 16, 400],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Crawler,
                allied: true,
                at: [520, 16, 280],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::PowerPlantT3,
                allied: true,
                at: [220, 16, 660],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::TurretT1,
                allied: true,
                at: [880, 16, 120],
                weapon: None,
            },
        ],
    );
    let depot_uid = 2usize;
    let loader_uid = 3usize;
    let crawler_uid = 4usize;
    let huge_plant_uid = 5usize;
    let far_turret_uid = 6usize;

    // 1. Live-battle security: enemy track & free prebuilt track MUST be rejected during Fighting!
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[120, 16, 400], [820, 16, 400], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: false,
            prebuilt: false,
        }),
        Outcome::Rejected
    );
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[120, 16, 400], [820, 16, 400], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: true,
        }),
        Outcome::Rejected
    );
    // 2. Native tunnel rule: laying track straight through undug solid rock MUST be rejected!
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[320, 16, 700], [780, 16, 700], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Rejected
    );

    // 3. Build a 3-lane mainline cleanly -> depot registers as 3-lane and supports queue/cancel/HUD!
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [820, 16, 400]], 3, true)
        .unwrap();
    assert_eq!(r.rails.as_ref().unwrap().depots[0].lanes, 3);
    assert_eq!(
        r.execute_command(Command::QueueRailCar {
            depot: depot_uid,
            kind: RangeUnitKind::RailDeck,
            lanes_w: 3,
            len_slots: 3,
            train: None,
        }),
        Outcome::Queued
    );
    assert_eq!(r.production_queue(depot_uid), Some(vec![RangeUnitKind::RailDeck]));
    assert_eq!(r.production_front(depot_uid), Some(RangeUnitKind::RailDeck));
    assert!(r.production_progress(depot_uid).is_some());
    assert!(r.production_lines().contains(&depot_uid));
    assert_eq!(
        r.execute_command(Command::Cancel { actor: depot_uid }),
        Outcome::Applied
    );
    assert_eq!(r.production_queue(depot_uid), None);

    // 4. Mount guards: oversized PowerPlantT3 on 1-lane deck, far turret (>360), huge offset[1],
    //    and ToggleRailBore on non-borer train MUST all be rejected!
    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(280),
            1,
            &[(RangeUnitKind::RailLoco, 1, 2), (RangeUnitKind::RailDeck, 1, 2)],
        )
        .unwrap();
    let deck_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[1]
        .unit_id;
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: huge_plant_uid,
            offset: [0, 16, 0],
            yaw: 0,
        }),
        Outcome::Rejected
    );
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: far_turret_uid,
            offset: [0, 16, 0],
            yaw: 0,
        }),
        Outcome::Rejected
    );
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: huge_plant_uid,
            offset: [0, 5000, 0],
            yaw: 0,
        }),
        Outcome::Rejected
    );
    assert_eq!(
        r.execute_command(Command::ToggleRailBore {
            train: tid,
            enabled: true,
        }),
        Outcome::Rejected
    );

    // 5. Save/restore while Crawler is actively hauling to RailLoader (`store == 0`) MUST succeed!
    let crawler_tank = r.mining.as_ref().unwrap().tank(crawler_uid).unwrap();
    r.matter.economy.ledger.generate(crawler_tank, 20_000_000);
    assert_eq!(
        r.execute_command(Command::UnloadCrawler {
            actor: crawler_uid,
            dock: Some(loader_uid),
        }),
        Outcome::Applied
    );
    r.step();
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let snap = r.snapshot();
    let restored = BlastRange::restore(cfg, &snap)
        .expect("snapshot while Crawler is hauling to RailLoader must restore cleanly");
    assert_eq!(r.state_hash(), restored.state_hash());

    // 6. PublishedRail replica parity checks (`sample_stride_cells == 16`, `edge`/`s_cells`).
    let pr = r
        .rails
        .as_ref()
        .unwrap()
        .publish(&r.matter.economy.ledger);
    assert_eq!(pr.sections[0].sample_stride_cells, 16);
    assert_eq!(pr.sections[0].s0_cells, 0);
    assert_eq!(pr.trains[0].edge, 0);
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn carbon_p0_crossing_overflow_mounted_collapse_and_dead_train_retirement() {
    let mut r = flat_rail_range(
        [1024, 128, 1024],
        Vec::new(),
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [400, 16, 260],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::TurretT1,
                allied: true,
                at: [300, 16, 260],
                weapon: None,
            },
        ],
    );
    let tank_uid = 2usize;
    let turret_uid = 3usize;
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [860, 16, 400]], 3, true)
        .unwrap();
    assert_eq!(
        r.execute_command(Command::AddRailCrossing { edge: 0, s: 280 }),
        Outcome::Applied
    );

    // P0-01: distant destination (`|dx|, |dz| > 2000`) must not overflow in `crossing_holds_unit`.
    r.units[tank_uid].motion.destination = Some([4800, 4800]);
    let _ = r.crossing_holds_unit(tank_uid);

    // Spawn a custom 3x3 RailDeck consist and mount a TurretT1 onto it.
    let tid = r
        .spawn_rail_train_at(
            true,
            3,
            0,
            Fx::from_int(300),
            1,
            &[(RangeUnitKind::RailDeck, 3, 3)],
        )
        .unwrap();
    let deck_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[0]
        .unit_id;
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: turret_uid,
            offset: [0, 16, 0],
            yaw: 0,
        }),
        Outcome::Applied
    );

    // Destroy the RailDeck core canonically and step so mounted collapse + dead-train retirement run!
    {
        let u = &mut r.units[deck_uid];
        let root_before = u.removed.len();
        let seg_before = u.seg_removed.len();
        let (nx, ny, nz) = (
            usize::from(u.body.vol.nx),
            usize::from(u.body.vol.ny),
            usize::from(u.body.vol.nz),
        );
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    if u.body.vol.get(x, y, z) && u.body.part_at(x, y, z) == voxel::Part::Core {
                        let k = [x as u8, y as u8, z as u8];
                        if u.body.remove(x, y, z) {
                            u.removed.push(k);
                        }
                    }
                }
            }
        }
        u.refresh_damage(deck_uid);
        r.matter
            .annihilate_removed(deck_uid, &r.units[deck_uid], root_before, seg_before);
    }
    r.step();
    assert!(r.matter.economy.ledger.balanced());

    // P0-02: mounted TurretT1 must be canonically dead (0 core voxels, !alive).
    assert!(
        !r.units[turret_uid].status.alive,
        "mounted building must collapse when host RailDeck is destroyed"
    );
    // NEW-P0-1: 100%-destroyed train must retire and release edge lane reservations.
    let rails = r.rails.as_ref().unwrap();
    assert!(
        rails.trains[usize::from(tid)].is_none(),
        "train with all cars dead must retire and free its slot"
    );
    assert!(
        rails.edges[0]
            .as_ref()
            .unwrap()
            .lane_reservations
            .iter()
            .all(Option::is_none),
        "retired dead train must release all lane reservations"
    );

    // P0-02 + NEW-P0-2: snapshot/restore after retirement of custom 3x3 RailDeck & collapsed turret
    // must restore bit-exactly without resurrecting the turret or mismatching body tables!
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let snap = r.snapshot();
    let restored = BlastRange::restore(cfg, &snap)
        .expect("snapshot with retired custom 3x3 RailDeck & collapsed mounted turret must restore");
    assert!(!restored.units[turret_uid].status.alive);
    assert_eq!(r.state_hash(), restored.state_hash());
}

#[test]
fn carbon_p0_underpass_hunt_restore_envelope99_isolation_and_replica_near_rail() {
    let mut r = flat_rail_range(
        [1024, 160, 1024],
        vec![
            RangeBlock {
                min: [120, 16, 340],
                max: [260, 56, 460],
                material: 6,
            },
            RangeBlock {
                min: [620, 16, 340],
                max: [780, 56, 460],
                material: 6,
            },
        ],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: true,
                at: [440, 16, 260],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [440, 16, 560],
                weapon: None,
            },
        ],
    );
    let allied_tank = 2usize;
    let enemy_tank = 3usize;
    r.add_prebuilt_rail_for_test(&[[180, 56, 400], [700, 56, 400]], 1, true)
        .unwrap();
    assert_eq!(
        r.execute_command(Command::Order {
            actor: allied_tank,
            order: super::battle::Order::Attack(enemy_tank),
            destination: None,
        }),
        Outcome::Applied
    );
    for _ in 0..8 {
        r.step();
    }

    // P0-03: active Hunt crossing under an elevated rail bridge restores bit-exactly!
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let snap = r.snapshot();
    let mut restored = BlastRange::restore(cfg.clone(), &snap).expect("underpass Hunt restores");
    assert_eq!(r.state_hash(), restored.state_hash());
    for _ in 0..6 {
        r.step();
        restored.step();
    }
    assert_eq!(r.state_hash(), restored.state_hash());

    // P0-08: client replica (`rails == None`, `published_rail == Some`) answers `near_allied_rail`.
    let mut frame = super::published_frame::PublishedSimFrame::default();
    r.export_published_frame(&mut frame);
    let mut replica = BlastRange::restore(cfg.clone(), &snap).unwrap();
    replica.set_replica_mode(true);
    replica.rails = None;
    replica.apply_published_frame(&mut frame);
    assert!(replica.rails.is_none());
    assert!(
        replica.near_allied_rail([440, 16, 400], true),
        "replica must recognize allied rail proximity from published_rail"
    );
    assert!(!replica.near_allied_rail([900, 16, 900], true));

    // P0-04: Envelope 99 must reject aliased container IDs (e.g. loader buffer == allied store).
    let store_id = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    let bad_rails = {
        let mut clone = r.rails.clone().unwrap();
        clone.loaders.push(super::rail::RailLoaderState {
            unit_id: allied_tank,
            edge: 0,
            s: Fx::from_int(200),
            allied: true,
            mode: LoaderMode::LoadToTrain,
            buffer: store_id,
        });
        clone
    };
    let mut non_rail = std::collections::BTreeSet::new();
    non_rail.insert(store_id);
    let bad_snap = super::rail::SavedRailEnvelope {
        network: bad_rails,
        dynamic_spans: Vec::new(),
        owned_shields: Vec::new(),
        custom_bodies: Vec::new(),
    };
    assert!(
        !bad_snap.validate_against(
            r.size(),
            &r.units,
            |id| r.allied(id),
            &r.matter.economy.ledger,
            &non_rail,
        ),
        "validate_against must reject a loader buffer aliasing the allied store container"
    );
}

#[test]
fn carbon_p0_borer_post_flush_credit_full_hopper_pause_and_zero_pulverised() {
    let ore_mountain = RangeBlock {
        min: [340, 16, 300],
        max: [620, 96, 500],
        material: 17,
    };
    let mut r = flat_rail_range([1024, 160, 1024], vec![ore_mountain], Vec::new());
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [336, 16, 400]], 1, true)
        .unwrap();
    let tid = r
        .spawn_rail_train_at(
            true,
            1,
            0,
            Fx::from_int(210),
            1,
            &[(RangeUnitKind::RailBorer, 1, 2), (RangeUnitKind::RailWagon, 1, 2)],
        )
        .unwrap();
    // Fill borer & wagon hoppers almost to capacity so the borer must credit confirmed digs
    // and then pause cleanly without ever pulverising rock!
    let (borer_cid, wagon_cid) = {
        let t = r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap();
        (t.cars[0].cargo.unwrap(), t.cars[1].cargo.unwrap())
    };
    let cap_b = r.matter.economy.ledger.room(borer_cid);
    let cap_w = r.matter.economy.ledger.room(wagon_cid);
    r.matter.economy.ledger.generate(borer_cid, cap_b);
    r.matter.economy.ledger.generate(wagon_cid, cap_w.saturating_sub(25_000));
    let pulv_before = r.matter.economy.ledger.sunk(crate::matter::Sink::Pulverised);

    assert_eq!(
        r.execute_command(Command::ToggleRailBore {
            train: tid,
            enabled: true,
        }),
        Outcome::Applied
    );
    for _ in 0..30 {
        r.step();
        assert!(r.matter.economy.ledger.balanced());
    }
    assert_eq!(
        r.matter.economy.ledger.sunk(crate::matter::Sink::Pulverised),
        pulv_before,
        "RailBorer must NEVER sink bored rock to Sink::Pulverised"
    );
    assert!(
        r.matter.economy.ledger.held(wagon_cid) > cap_w.saturating_sub(25_000),
        "RailBorer must credit confirmed post-flush ore into wagon hopper"
    );
    // Once full, velocity must halt at zero (hopper-full pause).
    assert_eq!(
        r.rails.as_ref().unwrap().trains[usize::from(tid)]
            .as_ref()
            .unwrap()
            .vel,
        Fx::ZERO,
        "RailBorer must pause when all hoppers are full"
    );

    // P1-09: WaitingSignal cannot be bypassed by ToggleRailBore.
    r.rails.as_mut().unwrap().trains[usize::from(tid)]
        .as_mut()
        .unwrap()
        .state = TrainState::WaitingSignal;
    assert_eq!(
        r.execute_command(Command::ToggleRailBore {
            train: tid,
            enabled: true,
        }),
        Outcome::Rejected
    );
}

#[test]
fn carbon_p0_p1_depot_escrow_couple_unmount_mid_edge_split_repair_demolish_and_shuttle() {
    let mut r = flat_rail_range(
        [1024, 128, 1024],
        vec![
            RangeBlock {
                min: [120, 16, 620],
                max: [240, 36, 740],
                material: 6,
            },
            RangeBlock {
                min: [380, 16, 620],
                max: [520, 36, 740],
                material: 6,
            },
        ],
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::RailDepot,
                allied: true,
                at: [260, 16, 400],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::TurretT1,
                allied: true,
                at: [360, 16, 260],
                weapon: None,
            },
        ],
    );
    let depot_uid = 2usize;
    let turret_uid = 3usize;
    let store = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    r.matter.economy.ledger.generate(store, 200_000_000);

    // Mainline edge 0: [120, 16, 400] -> [840, 16, 400].
    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [840, 16, 400]], 3, true)
        .unwrap();
    // P1-04 / mid-edge junction split: branch starting midway along edge 0 at [500, 16, 400]!
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[500, 16, 400], [500, 16, 200], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Applied
    );
    assert!(
        r.rails.as_ref().unwrap().edges.iter().flatten().count() >= 3,
        "branching off mid-edge must split the host edge and create a junction node"
    );

    // P1-01: progressive bridge across chasm (x=240..380 at y=36, z=680) registers DynamicSpan on completion!
    assert_eq!(
        r.execute_command(Command::BuildRail {
            waypoints: [[180, 36, 680], [440, 36, 680], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Applied
    );
    let bridge_edge = (r.rails.as_ref().unwrap().edges.len() - 1) as u16;
    for _ in 0..160 {
        r.step();
        assert!(r.matter.economy.ledger.balanced());
        if r.rails.as_ref().unwrap().edge_passable(bridge_edge) {
            break;
        }
    }
    assert!(
        r.rails.as_ref().unwrap().edge_passable(bridge_edge),
        "progressive bridge must finish construction"
    );
    assert!(
        !r.dynamic_spans.is_empty(),
        "progressively built rail bridge must register collapsible DynamicSpan piers"
    );

    // P0-10: depot streams escrow per tick and Cancel refunds escrow cleanly!
    let store_before_q = r.matter.economy.ledger.held(store);
    assert_eq!(
        r.execute_command(Command::QueueRailCar {
            depot: depot_uid,
            kind: RangeUnitKind::RailDeck,
            lanes_w: 2,
            len_slots: 2,
            train: None,
        }),
        Outcome::Queued
    );
    for _ in 0..5 {
        r.step();
    }
    let (_, _, paid_mid, price_mid) = r.rail_depot_progress(depot_uid).expect("active depot progress");
    assert!(
        paid_mid > 0 && paid_mid < price_mid,
        "RailDepot must stream escrow incrementally each tick (paid={paid_mid}, price={price_mid})"
    );
    assert_eq!(
        r.execute_command(Command::Cancel { actor: depot_uid }),
        Outcome::Applied
    );
    assert_eq!(
        r.matter.economy.ledger.held(store),
        store_before_q,
        "cancelling a RailDepot order must refund streamed escrow back to the side store"
    );
    assert!(r.matter.economy.ledger.balanced());

    // P0-10 (`CoupleTrains`) + P1-16 (`UnmountFromRailDeck`) + P1-15 (`AppendRailStop`) + P1-02 reversal:
    let t_lead = r
        .spawn_rail_train_at(true, 1, 0, Fx::from_int(300), 1, &[(RangeUnitKind::RailLoco, 1, 2)])
        .unwrap();
    let t_rear = r
        .spawn_rail_train_at(true, 2, 0, Fx::from_int(140), 1, &[(RangeUnitKind::RailDeck, 2, 2)])
        .unwrap();
    let deck_uid = r.rails.as_ref().unwrap().trains[usize::from(t_rear)]
        .as_ref()
        .unwrap()
        .cars[0]
        .unit_id;
    assert_eq!(
        r.execute_command(Command::CoupleTrains {
            lead: t_lead,
            rear: t_rear,
        }),
        Outcome::Applied
    );
    assert!(r.rails.as_ref().unwrap().trains[usize::from(t_rear)].is_none());
    assert_eq!(
        r.rails.as_ref().unwrap().trains[usize::from(t_lead)]
            .as_ref()
            .unwrap()
            .cars
            .len(),
        2
    );

    // Mount -> Unmount roundtrip (`P1-16`).
    assert_eq!(
        r.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: turret_uid,
            offset: [0, 16, 0],
            yaw: 0,
        }),
        Outcome::Applied
    );
    assert!(r.is_mounted_on_rail(turret_uid));
    assert_eq!(
        r.execute_command(Command::UnmountFromRailDeck {
            building: turret_uid,
        }),
        Outcome::Applied
    );
    assert!(!r.is_mounted_on_rail(turret_uid));

    // P1-15 (`AppendRailStop`) shuttle loop:
    assert_eq!(
        r.execute_command(Command::AppendRailStop {
            train: t_lead,
            edge: 0,
            s: 360,
            action: 0,
        }),
        Outcome::Applied
    );
    assert_eq!(
        r.execute_command(Command::AppendRailStop {
            train: t_lead,
            edge: 0,
            s: 120,
            action: 0,
        }),
        Outcome::Applied
    );
    // Origin stop (300) is auto-seeded on first AppendRailStop so Shift+RMB forms a shuttle loop!
    assert_eq!(
        r.rails.as_ref().unwrap().trains[usize::from(t_lead)]
            .as_ref()
            .unwrap()
            .schedule
            .len(),
        3
    );

    // P1-11 (`RepairRail` & `DemolishRail`) on the unoccupied bridge edge:
    if let Some(sid) = r.rails.as_ref().unwrap().edges[usize::from(bridge_edge)]
        .as_ref()
        .unwrap()
        .sections
        .first()
        .copied()
    {
        r.rails.as_mut().unwrap().sections[sid as usize]
            .as_mut()
            .unwrap()
            .state = super::rail::SectionState::Damaged;
    }
    assert_eq!(
        r.execute_command(Command::RepairRail { edge: bridge_edge }),
        Outcome::Applied
    );
    assert_eq!(
        r.execute_command(Command::DemolishRail { edge: bridge_edge }),
        Outcome::Applied
    );
    assert!(r.rails.as_ref().unwrap().edges[usize::from(bridge_edge)].is_none());
    assert!(r.matter.economy.ledger.balanced());

    // P0-10 (`UncoupleTrain`): detach the 2-lane RailDeck back off `t_lead` cleanly!
    assert_eq!(
        r.execute_command(Command::UncoupleTrain { train: t_lead }),
        Outcome::Applied
    );
    assert_eq!(
        r.rails.as_ref().unwrap().trains[usize::from(t_lead)]
            .as_ref()
            .unwrap()
            .cars
            .len(),
        1
    );
    assert!(
        r.rails.as_ref().unwrap().trains.iter().flatten().count() >= 2,
        "UncoupleTrain must split the tail car into its own independent consist"
    );
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn polish_rail_field_factory_rally_loader_buffer_drain_and_stock_skirmish_28() {
    // 1. Verify STOCK[28] (`skirmish-rail-frontline.ron`) applies onto `range-km.ron` at ground_level=80
    //    and loads cleanly into `BlastRange` with all rails, depots, and loaders registered (`P1-13`)!
    let preset = modding::range_skirmish::stock(28).expect("stock skirmish 28 exists");
    assert_eq!(preset.title, "Железнодорожный рубеж");
    let stock_km =
        RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
    let layout = preset
        .apply_to(stock_km)
        .expect("skirmish 28 applies to range-km")
        .with_ground_level(80)
        .expect("skirmish 28 shifts cleanly to ground_level 80");
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let mut r_skirm = BlastRange::with_layout(cfg.clone(), layout).expect("skirmish 28 builds BlastRange");
    r_skirm.start_battle().unwrap();
    {
        let rails = r_skirm.rails.as_ref().unwrap();
        assert_eq!(rails.edges.iter().flatten().count(), 4);
        assert_eq!(rails.loaders.len(), 2);
        assert_eq!(rails.depots.len(), 1);
        assert_eq!(rails.crossings.len(), 1);
        assert_eq!(rails.trains.iter().flatten().count(), 2);
        assert!(rails.sections.iter().flatten().any(|s| s.kind == SectionKind::Bridge));
        assert!(rails.sections.iter().flatten().any(|s| s.kind == SectionKind::Trench));
        assert_eq!(rails.trains[0].as_ref().unwrap().cars[1].mounted.len(), 2);
    }
    for _ in 0..5 {
        r_skirm.step();
        assert!(r_skirm.matter.economy.ledger.balanced());
    }
    let snap = r_skirm.snapshot();
    let mut restored_skirm = BlastRange::restore(cfg, &snap).expect("skirmish 28 snapshot restores");
    assert_eq!(r_skirm.state_hash(), restored_skirm.state_hash());
    // Client replica must receive both starting trains AND wide 3x3 RailDeck voxel geometry!
    let replica = r_skirm.build_replica().expect("skirmish 28 replica builds");
    assert_eq!(replica.units.len(), r_skirm.units.len());
    let deck_uid = r_skirm.rails.as_ref().unwrap().trains[0].as_ref().unwrap().cars[1].unit_id;
    assert_eq!(
        (
            replica.units[deck_uid].body.vol.nx,
            replica.units[deck_uid].body.vol.nz,
            replica.units[deck_uid].body.mm,
        ),
        (
            r_skirm.units[deck_uid].body.vol.nx,
            r_skirm.units[deck_uid].body.vol.nz,
            r_skirm.units[deck_uid].body.mm,
        ),
        "client replica must sync custom wide 3x3 RailDeck voxel body dimensions"
    );
    for _ in 0..5 {
        r_skirm.step();
        restored_skirm.step();
    }
    assert_eq!(r_skirm.state_hash(), restored_skirm.state_hash());

    // 2. Verify `Order::Rally` on `RailFieldFactory` (`P2-8`) and `RailLoader` buffer drain
    //    when toggled to `UnloadFromTrain` (`P2-6`)!
    let mut r = flat_rail_range(
        [1024, 128, 1024],
        Vec::new(),
        vec![
            RangeUnitDef {
                kind: RangeUnitKind::RailFieldFactory,
                allied: true,
                at: [300, 16, 260],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::RailLoader,
                allied: true,
                at: [400, 16, 400],
                weapon: None,
            },
        ],
    );
    let factory_uid = 2usize;
    let loader_uid = 3usize;
    assert_eq!(
        r.execute_command(Command::Order {
            actor: factory_uid,
            order: super::battle::Order::Rally([500, 260]),
            destination: None,
        }),
        Outcome::Applied,
        "RailFieldFactory must accept Order::Rally"
    );

    r.add_prebuilt_rail_for_test(&[[120, 16, 400], [820, 16, 400]], 1, true)
        .unwrap();
    let buf_cid = r.rails.as_ref().unwrap().loaders[0].buffer;
    r.matter.economy.ledger.generate(buf_cid, 20_000_000);
    // Toggle loader from LoadToTrain -> UnloadFromTrain: leftover buffer ore must refine & drain into allied store!
    assert_eq!(
        r.execute_command(Command::ToggleRailLoaderMode { loader: loader_uid }),
        Outcome::Applied
    );
    let store = r.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    let store_before = r.matter.economy.ledger.held(store);
    for _ in 0..8 {
        r.step();
        assert!(r.matter.economy.ledger.balanced());
    }
    assert!(
        r.matter.economy.ledger.held(buf_cid) < 20_000_000
            && r.matter.economy.ledger.held(store) > store_before,
        "UnloadFromTrain RailLoader must drain leftover buffer ore into allied store"
    );
}

#[test]
fn rail_replica_single_lane_split_and_restore_without_production() {
    // The first complete frame is also the only rail roster on the replica.
    let preset = modding::range_skirmish::stock(28).expect("stock 28");
    let stock_km = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
    let layout = preset.apply_to(stock_km).unwrap();
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let mut sim = BlastRange::with_layout(cfg.clone(), layout).unwrap();
    sim.start_battle().unwrap();

    let mut replica = sim.build_replica().expect("replica builds");
    assert!(
        replica.rails.is_none(),
        "P0-1: client replica must clear stale local `rails` so all queries read live `published_rail`"
    );
    assert!(replica.published_rail.is_some());

    // Queue a car in depot on authoritative sim, publish frame, and verify replica sees live queue!
    let depot_uid = sim.rails.as_ref().unwrap().depots[0].unit_id;
    assert!(
        sim.execute_command(Command::QueueRailCar {
            depot: depot_uid,
            kind: RangeUnitKind::RailWagon,
            lanes_w: 1,
            len_slots: 2,
            train: None,
        })
        .accepted()
    );
    sim.step();
    let mut frame = crate::blast::published_frame::PublishedSimFrame::new();
    sim.export_published_frame_for_epoch(1, &mut frame);
    replica.apply_published_frame(&mut frame);
    assert!(replica.rails.is_none());
    assert_eq!(
        replica.rail_depot_queue_kinds(depot_uid).unwrap().len(),
        1,
        "P0-1: replica must observe live RailDepot queue via published_rail"
    );
    assert!(
        replica.rail_depot_progress(depot_uid).is_some(),
        "P0-1: replica must observe live RailDepot build progress"
    );
    // P1-4: Replica must reject BuildRail straight through the solid eastern ridge (`x = 1264..1480`)!
    assert_eq!(
        replica.execute_command(Command::BuildRail {
            waypoints: [[1240, 32, 680], [1420, 32, 680], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Rejected,
        "P1-4: client replica must reject BuildRail through solid unbored rock"
    );

    // Leaving replica mode clears stale `published_rail` (`P0-1`).
    replica.set_replica_mode(false);
    assert!(replica.published_rail.is_none());

    // 2. P0-2: Longitudinal uncoupling MUST succeed on BOTH the 1-lane borer consist (edge 3)
    //    AND the full-width 3-lane armored frontline consist (edge 2) in STOCK[28], keeping
    //    `Ledger::balanced()` and clean re-coupling!
    let pre_trains = sim.rails.as_ref().unwrap().trains.iter().flatten().count();
    let tail = frontline_spur_clearance(&sim);
    let pos = sim.units[tail].motion.pos;
    assert_eq!(
        sim.execute_command(Command::UncoupleTrain { train: 1 }),
        Outcome::Applied,
        "P0-2: 1-lane RailBorer consist on edge 3 must uncouple longitudinally"
    );
    assert_eq!(sim.units[tail].motion.pos, pos, "the detached locomotive must stay put");
    assert_eq!(
        sim.execute_command(Command::UncoupleTrain { train: 0 }),
        Outcome::Applied,
        "P0-2: full-width 3-lane frontline train on edge 2 must uncouple longitudinally"
    );
    assert_eq!(
        sim.rails.as_ref().unwrap().trains.iter().flatten().count(),
        pre_trains + 2
    );
    for _ in 0..4 {
        sim.step();
        assert!(sim.matter.economy.ledger.balanced());
    }
    // Re-couple the detached tail back onto the 3-lane frontline consist cleanly.
    assert_eq!(
        sim.execute_command(Command::CoupleTrains { lead: 0, rear: 3 }),
        Outcome::Applied,
        "P0-2: longitudinally uncoupled consist must re-couple cleanly"
    );
    assert!(sim.matter.economy.ledger.balanced());

    // 3. P0-3: Snapshot -> Restore MUST succeed on a map with `rail_trains` and `economy: None`!
    let mut no_econ = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    no_econ.size = [512, 128, 512];
    no_econ.ground_level = 16;
    no_econ.clear_min = [16, 16];
    no_econ.clear_max = [496, 496];
    no_econ.blocks.clear();
    no_econ.shields.clear();
    no_econ.course = None;
    no_econ.battle = true;
    no_econ.endless_battle = true;
    no_econ.economy = None;
    no_econ.units = vec![
        RangeUnitDef {
            kind: RangeUnitKind::Base,
            allied: true,
            at: [100, 16, 100],
            weapon: None,
        },
        RangeUnitDef {
            kind: RangeUnitKind::Base,
            allied: false,
            at: [400, 16, 100],
            weapon: None,
        },
    ];
    no_econ.rails = vec![modding::rail::RangeRailLine {
        waypoints: vec![[80, 16, 300], [420, 16, 300]],
        lanes: 1,
        allied: true,
        prebuilt: true,
    }];
    no_econ.rail_trains = vec![modding::rail::RangeRailTrain {
        allied: true,
        edge: 0,
        s: 240,
        dir: 1,
        lanes: 1,
        cars: vec![(RangeUnitKind::RailLoco, 1, 2)],
        mounts: Vec::new(),
    }];
    let mut r_ne = BlastRange::with_layout(cfg.clone(), no_econ).expect("no-econ rail layout");
    r_ne.start_battle().unwrap();
    r_ne.step();
    let snap = r_ne.snapshot();
    let mut restored_ne =
        BlastRange::restore(cfg, &snap).expect("P0-3: rail_trains without economy must restore");
    assert_eq!(r_ne.state_hash(), restored_ne.state_hash());
    r_ne.step();
    restored_ne.step();
    assert_eq!(r_ne.state_hash(), restored_ne.state_hash());
}

#[test]
fn carbon_v2_p0_p1_replica_prebuilt_reset_deadlock_pass1_and_outbox() {
    use crate::blast::placement::Validator;

    let mut cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    // 1. P0-1: Resetting an ALREADY-ACTIVE client replica onto `STOCK[28]` MUST stamp
    // 100% of `prebuilt: true` canyon bridge voxels in `replica.world` AND keep `rails == None`!
    let base_layout = modding::range::RangeLayout::from_ron(include_str!(
        "../../../data/range-rail-frontline.ron"
    ))
    .expect("rail frontline layout");
    cfg.edits_per_tick = 4096;
    let mut replica = BlastRange::new(cfg.clone());
    replica.set_replica_mode(true);
    let validator = Validator::default();
    replica
        .reset_world(cfg.clone(), Some(base_layout.clone()), &validator)
        .expect("reset replica onto prebuilt rail layout");
    assert!(replica.replica_mode);
    assert!(
        replica.rails.is_none(),
        "P0-1: replica must never keep authoritative rails after reset_world"
    );
    assert!(
        replica.published_rail.is_some(),
        "P0-1: replica must publish initial rail snapshot after reset_world"
    );
    let bridge_solid_count = (540..700u32)
        .filter(|&x| replica.world.solid(x, 31, 680))
        .count();
    assert!(
        bridge_solid_count >= 50,
        "P0-1: prebuilt 3-lane canyon bridge deck voxels must be present in replica.world (found {bridge_solid_count})"
    );

    // 2. P1-3 & P2-3: Rejected replica rail command must NEVER enter `client_outbox`,
    // and valid `QueueRailCar` on replica must return `Outcome::Queued`.
    // Same reset sequence as SimWorkerClient::reset_world_observing.
    replica.enable_client_outbox(true);
    let _ = replica.take_client_outbox();
    let bad_rail = Command::BuildRail {
        waypoints: [[100, 32, 400], [500, 32, 400], [0, 0, 0]],
        count: 2,
        lanes: 1,
        allied: true,
        prebuilt: true,
    };
    assert_eq!(replica.execute_command(bad_rail), Outcome::Rejected);
    assert!(
        replica.take_client_outbox().is_empty(),
        "P1-3: rejected replica rail commands must NOT be forwarded into client_outbox"
    );
    let depot_uid = replica
        .units
        .iter()
        .position(|u| u.kind == RangeUnitKind::RailDepot && u.status.alive)
        .expect("depot in rail frontline layout");
    assert_eq!(
        replica.execute_command(Command::QueueRailCar {
            depot: depot_uid,
            kind: RangeUnitKind::RailWagon,
            lanes_w: 1,
            len_slots: 2,
            train: None,
        }),
        Outcome::Queued,
        "P2-3: replica QueueRailCar must return Outcome::Queued"
    );
    assert_eq!(replica.take_client_outbox().len(), 1);

    // 3. P0-2: Dead-end spur (`dist_to_exit <= 260 && next_info.is_none()`) must NEVER deadlock
    // in `WaitingSignal`, and `Boring` must brake into `WaitingSignal` when blocked ahead.
    let mut sim = BlastRange::with_layout(cfg.clone(), base_layout.clone()).unwrap();
    assert!(!replica.world.has_pending_edits());
    assert!(replica.world.flush_epoch() > 1, "exercise a multi-flush scene change");
    let pitch = sim.rail_tuning().lane_pitch_cells as u32;
    let floor = 32 - sim.rail_tuning().bridge_deck_thick_cells as u32;
    for center in [680 - pitch, 680, 680 + pitch] {
        let mut spine = 0;
        for x in 540..700u32 {
            spine += usize::from(sim.world.solid(x, 31, center));
            for z in center - 16..=center + 16 {
                for y in floor..=32 {
                    assert_eq!(
                        replica.world.material(x,y,z), sim.world.material(x,y,z),
                        "bridge material mismatch at ({x}, {y}, {z})",
                    );
                }
            }
        }
        assert!(spine >= 50, "missing span along lane {center} ({spine})");
    }
    sim.start_battle().unwrap();
    {
        let rails = sim.rails.as_mut().unwrap();
        // Borer train `tid = 1` sits on dead-end spur `edge 3` 24 cells before its end (within lookahead).
        rails.trains[1].as_mut().unwrap().state = TrainState::WaitingSignal;
        rails.step_signals();
        assert_ne!(
            rails.trains[1].as_ref().unwrap().state,
            TrainState::WaitingSignal,
            "P0-2: clear dead-end spur must release WaitingSignal instead of deadlocking forever"
        );
    }

    // 4. P1-1 & P2-2: Carbon's exact 2× uncouple repro on `STOCK[28]` 3-lane frontline train (`tid = 0`):
    // - 1st uncouple detaches `RailWagon(1)` (`tid = 2`) longitudinally without sideways teleport.
    // - 2nd uncouple detaches `RailDeck(3)` (`tid = 3`) while `tid = 0` narrows to `RailLoco(1)`.
    // - Now `tid = 0` (1 lane, lower ID) and `tid = 3` (3 lanes, higher ID) share `edge 2`:
    //   `step_signals()` Pass 1 MUST reserve ALL 3 lanes (`res[0]=Some(3)`, `res[1]=Some(0)`, `res[2]=Some(3)`).
    let (wagon_uid, deck_uid) = {
        let t0 = sim.rails.as_ref().unwrap().trains[0].as_ref().unwrap();
        (t0.cars[2].unit_id, t0.cars[1].unit_id)
    };
    let wp_before = sim.units[wagon_uid].motion.pos.map(Fx::to_int_trunc);
    assert_eq!(
        sim.execute_command(Command::UncoupleTrain { train: 0 }),
        Outcome::Applied,
        "P2-2: 1st longitudinal uncouple on 3-lane frontline train must succeed"
    );
    let wp_after = sim.units[wagon_uid].motion.pos.map(Fx::to_int_trunc);
    assert!(
        (wp_after[0] - wp_before[0]).abs() <= 4 && (wp_after[2] - wp_before[2]).abs() <= 4,
        "P2-2: uncoupled RailWagon must not teleport sideways (before={wp_before:?}, after={wp_after:?})"
    );
    let dp_before = sim.units[deck_uid].motion.pos.map(Fx::to_int_trunc);
    assert_eq!(
        sim.execute_command(Command::UncoupleTrain { train: 0 }),
        Outcome::Applied,
        "P1-1: 2nd longitudinal uncouple (detaching 3-lane RailDeck behind 1-lane RailLoco) must succeed"
    );
    let dp_after = sim.units[deck_uid].motion.pos.map(Fx::to_int_trunc);
    assert!(
        (dp_after[0] - dp_before[0]).abs() <= 4 && (dp_after[2] - dp_before[2]).abs() <= 4,
        "P2-2: uncoupled RailDeck must not teleport sideways (before={dp_before:?}, after={dp_after:?})"
    );
    {
        let rails = sim.rails.as_mut().unwrap();
        rails.step_signals();
        let res = rails.edges[2].as_ref().unwrap().lane_reservations;
        assert_eq!(
            res[0],
            Some(3),
            "P1-1: wide consist lane 0 must NOT be left None behind centered narrow lower-ID train"
        );
        assert_eq!(res[1], Some(0), "centered narrow lead loco holds lane 1");
        assert_eq!(
            res[2],
            Some(3),
            "P1-1: wide consist lane 2 must NOT be left None behind centered narrow lower-ID train"
        );
    }
    let _ = base_layout;
}

#[test]
fn carbon_v3_solid_6connected_bridges_bore_reset_trail_and_derail_factory() {
    use super::rail::SectionState;
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let layout = modding::range::RangeLayout::from_ron(include_str!(
        "../../../data/range-rail-frontline.ron"
    ))
    .expect("rail frontline layout");

    // 1. P0-1 (Ловушка А + Prebuilt bridge vs CollapseLayer):
    // Western canyon abutment section (`sec 2`, x=420..580) MUST be `SectionKind::Bridge`,
    // and perturbing a voxel in the bridge's `cy=0` chunk must NOT collapse ANY bridge deck voxel!
    let mut sim = BlastRange::with_layout(cfg.clone(), layout).unwrap();
    sim.start_battle().unwrap();
    {
        let rails = sim.rails.as_ref().unwrap();
        let sec2 = rails.sections[2].as_ref().expect("edge 0 sec 2");
        assert_eq!(
            sec2.kind,
            SectionKind::Bridge,
            "P0-1 Ловушка А: western canyon section x=420..580 must be Bridge, not Surface"
        );
    }
    // Perturb a canyon-floor voxel in the exact `cy=0` chunk beneath the bridge deck.
    sim.world.queue_edit(voxel::Edit::dig(600, 3, 680));
    let collapsed_before = sim.collapsed_cells;
    for _ in 0..10 {
        sim.step();
        assert!(sim.matter.economy.ledger.balanced());
    }
    assert_eq!(
        sim.collapsed_cells, collapsed_before,
        "P0-1: prebuilt 6-connected bridge must NOT collapse when a voxel in its chunk changes!"
    );
    let solid_span = (540..700u32)
        .filter(|&x| sim.world.solid(x, 31, 680))
        .count();
    assert_eq!(
        solid_span, 160,
        "P0-1: all 160 longitudinal bridge deck cells x=540..700 must be solid (zero 2x2 gaps)"
    );
    for &sid in &sim.rails.as_ref().unwrap().edges[0].as_ref().unwrap().sections {
        assert_eq!(
            sim.rails.as_ref().unwrap().sections[sid as usize]
                .as_ref()
                .unwrap()
                .state,
            SectionState::Operational
        );
    }

    // 2. P1-1: `ToggleRailBore { enabled: true }` after `DispatchTrain` clears stale schedule/route/target_vel
    // so a temporary `WaitingSignal` recovers cleanly into `TrainState::Boring`.
    assert_eq!(
        sim.execute_command(Command::DispatchTrain {
            train: 1,
            target_edge: 3,
            target_s: 280,
        }),
        Outcome::Applied
    );
    assert_eq!(
        sim.execute_command(Command::ToggleRailBore {
            train: 1,
            enabled: true,
        }),
        Outcome::Applied
    );
    {
        let rails = sim.rails.as_mut().unwrap();
        let t1 = rails.trains[1].as_mut().unwrap();
        assert_eq!(t1.state, TrainState::Boring);
        assert!(t1.schedule.is_empty(), "P1-1: ToggleRailBore must clear stale schedule");
        assert!(t1.route.is_empty(), "P1-1: ToggleRailBore must clear stale route");
        assert_eq!(t1.target_vel, Fx::ZERO, "P1-1: ToggleRailBore must zero target_vel");
        t1.state = TrainState::WaitingSignal;
        rails.step_signals();
        assert_eq!(
            rails.trains[1].as_ref().unwrap().state,
            TrainState::Boring,
            "P1-1: boring train paused by WaitingSignal must recover into TrainState::Boring"
        );
    }

    // 3. P0-1 (Ловушки Б & В): Player-built (`prebuilt: false`) 45° DIAGONAL bridge over a deep
    // canyon built under live `rail_edits_in_flight = 2048` + `CollapseLayer` every single tick!
    let mut diag = flat_rail_range(
        [768, 128, 768],
        vec![
            RangeBlock {
                min: [140, 16, 140],
                max: [260, 32, 520],
                material: 6,
            },
            RangeBlock {
                min: [380, 16, 140],
                max: [520, 32, 520],
                material: 6,
            },
            RangeBlock {
                min: [260, 4, 140],
                max: [380, 16, 520],
                material: 0,
            },
        ],
        Vec::new(),
    );
    let store = diag.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    diag.matter.economy.ledger.generate(store, 300_000_000);
    assert_eq!(
        diag.execute_command(Command::BuildRail {
            waypoints: [[200, 32, 200], [440, 32, 440], [0, 0, 0]],
            count: 2,
            lanes: 1,
            allied: true,
            prebuilt: false,
        }),
        Outcome::Applied,
        "45-degree diagonal player-built bridge must be accepted"
    );
    let mut built_tick = None;
    for tick in 0..140 {
        diag.step();
        assert!(diag.matter.economy.ledger.balanced());
        let all_op = diag
            .rails
            .as_ref()
            .unwrap()
            .sections
            .iter()
            .flatten()
            .all(|s| s.state == SectionState::Operational);
        if all_op {
            built_tick = Some(tick);
            break;
        }
    }
    assert!(
        built_tick.is_some(),
        "P0-1: 45-degree diagonal bridge must complete within 140 ticks under live budget"
    );
    // Step 15 MORE ticks AFTER completion so `CollapseLayer` + `invalidate_rail_from_changes`
    // run completely on the finished diagonal bridge!
    for _ in 0..15 {
        diag.step();
        assert!(diag.matter.economy.ledger.balanced());
    }
    assert_eq!(
        diag.collapsed_cells, 0,
        "P0-1 Ловушки Б & В: 45-degree player-built bridge must have ZERO collapsed cells!"
    );
    for sec in diag.rails.as_ref().unwrap().sections.iter().flatten() {
        assert_eq!(
            sec.state,
            SectionState::Operational,
            "P0-1: finished diagonal bridge section must remain Operational after CollapseLayer"
        );
    }
    // NEW-P1-1: Verify zero duplicate piers in `DynamicSpan.piers` across section junctions
    // AND after running `Command::RepairRail` on the bridge edge!
    let span_idx = diag.rails.as_ref().unwrap().edges[0]
        .as_ref()
        .unwrap()
        .dynamic_span_idx
        .expect("diagonal bridge dynamic span");
    let piers_before = diag.dynamic_spans[span_idx].piers.clone();
    assert!(!piers_before.is_empty());
    for (i, p) in piers_before.iter().enumerate() {
        assert!(
            !piers_before[..i].contains(p),
            "NEW-P1-1: bridge DynamicSpan.piers must never contain duplicate pier blocks"
        );
    }
    diag.rails.as_mut().unwrap().sections[0]
        .as_mut()
        .unwrap()
        .state = SectionState::Damaged;
    assert_eq!(
        diag.execute_command(Command::RepairRail { edge: 0 }),
        Outcome::Applied
    );
    for _ in 0..10 {
        diag.step();
    }
    assert_eq!(
        diag.dynamic_spans[span_idx].piers.len(),
        piers_before.len(),
        "NEW-P1-1: RepairRail must NOT duplicate piers in DynamicSpan.piers"
    );

    // 4. P2-1: `couple_trains` and `uncouple_tail` preserve `poff + lanes <= pe.lanes` on `trail`.
    let mut r_tr = flat_rail_range([1024, 128, 1024], Vec::new(), Vec::new());
    r_tr.add_prebuilt_rail_for_test(&[[100, 16, 400], [420, 16, 400]], 2, true)
        .unwrap();
    r_tr.add_prebuilt_rail_for_test(&[[420, 16, 400], [740, 16, 400]], 2, true)
        .unwrap();
    let t_lead = r_tr
        .spawn_rail_train_at(
            true,
            1,
            1,
            Fx::from_int(60),
            1,
            &[(RangeUnitKind::RailLoco, 1, 2)],
        )
        .unwrap();
    let t_rear = r_tr
        .spawn_rail_train_at(
            true,
            2,
            0,
            Fx::from_int(300),
            1,
            &[(RangeUnitKind::RailDeck, 2, 2)],
        )
        .unwrap();
    {
        let rails = r_tr.rails.as_mut().unwrap();
        // Simulate 1-lane lead having entered from edge 0 on lane `poff = 1`.
        rails.trains[usize::from(t_lead)]
            .as_mut()
            .unwrap()
            .trail
            .push((0, 1, 1));
        rails.trains[usize::from(t_lead)].as_mut().unwrap().lane_offset = 1;
        rails.couple_trains(t_lead, t_rear).expect("P2-1 couple with trail");
        let lead = rails.trains[usize::from(t_lead)].as_ref().unwrap();
        assert_eq!(lead.lanes, 2);
        assert_eq!(lead.lane_offset, 0);
        assert_eq!(
            lead.trail[0].2, 0,
            "P2-1: expanding consist must clamp trailing edge poff to pe.lanes - new_lanes (0)"
        );
    }

    // 5. P2-2: Mounted `RailFieldFactory` during `TrainState::Derailing` must NOT draw base store.
    let mut r_df = flat_rail_range(
        [1024, 128, 1024],
        Vec::new(),
        vec![RangeUnitDef {
            kind: RangeUnitKind::RailFieldFactory,
            allied: true,
            at: [300, 16, 260],
            weapon: None,
        }],
    );
    let fact_uid = r_df
        .units
        .iter()
        .position(|u| u.kind == RangeUnitKind::RailFieldFactory)
        .unwrap();
    let df_store = r_df.mining.as_ref().unwrap().haul.as_ref().unwrap().store(true);
    r_df.matter.economy.ledger.generate(df_store, 200_000_000);
    r_df.add_prebuilt_rail_for_test(&[[100, 16, 400], [820, 16, 400]], 2, true)
        .unwrap();
    let df_tid = r_df
        .spawn_rail_train_at(
            true,
            2,
            0,
            Fx::from_int(420),
            1,
            &[(RangeUnitKind::RailDeck, 2, 2)],
        )
        .unwrap();
    let deck_uid = r_df.rails.as_ref().unwrap().trains[usize::from(df_tid)]
        .as_ref()
        .unwrap()
        .cars[0]
        .unit_id;
    assert_eq!(
        r_df.execute_command(Command::MountOnRailDeck {
            deck: deck_uid,
            building: fact_uid,
            offset: [0, 16, 0],
            yaw: 0,
        }),
        Outcome::Applied
    );
    assert!(
        r_df.execute_command(Command::Produce {
            actor: fact_uid,
            kind: RangeUnitKind::Tank,
        })
        .accepted()
    );
    r_df.rails.as_mut().unwrap().trains[usize::from(df_tid)]
        .as_mut()
        .unwrap()
        .state = TrainState::Derailing;
    let store_before_derail = r_df.matter.economy.ledger.held(df_store);
    for _ in 0..6 {
        r_df.step();
        assert!(r_df.matter.economy.ledger.balanced());
    }
    assert_eq!(
        r_df.matter.economy.ledger.held(df_store),
        store_before_derail,
        "P2-2: mounted RailFieldFactory during TrainState::Derailing must NOT draw base store!"
    );
}

#[test]
fn rail_preview_prices_and_builds_the_physical_joint_seen_on_the_replica() {
    use super::rail::{RailPlanIssue::*, TrackFault};
    let mut r = flat_rail_range([640, 128, 640], vec![], vec![]);
    r.add_prebuilt_rail_for_test(&[[96, 16, 304], [512, 16, 304]], 1, true)
        .unwrap();
    let command = |[p, q]: [[i32; 3]; 2]| Command::BuildRail {
        waypoints: [p, q, [0; 3]],
        count: 2,
        lanes: 1,
        allied: true,
        prebuilt: false,
    };
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let mut client = BlastRange::restore(cfg.clone(), &r.snapshot()).unwrap();
    let mut frame = super::published_frame::PublishedSimFrame::new();
    r.export_published_frame(&mut frame);
    client.set_replica_mode(true);
    client.apply_published_frame(&mut frame);
    assert!(client.rails.is_none());
    let before = r.state_hash();
    let branch = [[288, 16, 287], [288, 16, 96]];
    let from_node = [[530, 16, 310], [512, 16, 512]];
    for (p, start) in [(branch, [288, 16, 304]), (from_node, [512, 16, 304])] {
        let local = r.rail_preview(&p, 1);
        let remote = client.rail_preview(&p, 1);
        assert_eq!(local.issue, None);
        assert_eq!(local.issue, remote.issue);
        assert!(local.cost_iu > 0);
        assert_eq!(local.cost_iu, remote.cost_iu);
        assert_eq!(local.bridge, remote.bridge);
        assert_eq!(local.samples, remote.samples);
        assert_eq!(local.samples[0].pos, start.map(Fx::from_int));
    }
    for (p, issue) in [
        ([[112, 16, 311], [480, 16, 304]], StartOverlap),
        ([[320, 16, 320], [438, 16, 321]], StartOverlap),
        ([[96, 16, 320], [96, 16, 292]], Geometry(TrackFault::Loop)),
    ] {
        assert_eq!(r.rail_preview(&p, 1).issue, Some(issue));
        assert_eq!(client.rail_preview(&p, 1).issue, Some(issue));
        assert_eq!(r.execute_command(command(p)), Outcome::Rejected);
        assert_eq!(r.state_hash(), before);
    }
    let near_edge = [[32, 16, 72], [32, 16, 512]];
    assert_eq!(
        r.rail_preview(&near_edge, 3).issue,
        Some(Geometry(TrackFault::Bounds))
    );
    let quote = r.rail_preview(&branch, 1);
    assert_eq!(r.execute_command(command(branch)), Outcome::Applied);
    let net = r.rails.as_ref().unwrap();
    let node = net
        .nodes
        .iter()
        .flatten()
        .find(|n| n.pos == [288, 16, 304])
        .unwrap();
    assert_eq!(node.edges.len(), 3);
    for &eid in &node.edges {
        let table = &net.chord_luts[&eid];
        let point = node.pos.map(Fx::from_int);
        assert!(table.first().unwrap().pos == point || table.last().unwrap().pos == point);
    }
    let (&id, _) = net
        .chord_luts
        .iter()
        .find(|(_, lut)| **lut == quote.samples)
        .expect("the same centreline reaches the crew");
    let billed = net.edges[id as usize]
        .as_ref()
        .unwrap()
        .sections
        .iter()
        .map(|&sid| net.sections[sid as usize].as_ref().unwrap().total_cost)
        .sum::<u64>();
    assert_eq!(billed, quote.cost_iu);
    let restore = BlastRange::restore(cfg, &r.snapshot()).expect("valid split graph");
    assert_eq!(restore.state_hash(), r.state_hash());
}

#[test]
fn rail_preview_refuses_partial_or_damaged_junctions_without_losing_a_slot() {
    use super::rail::{RailPlanIssue::*, SectionState};
    let mut r = flat_rail_range([640, 128, 640], vec![], vec![]);
    for z in [160, 432] {
        r.add_prebuilt_rail_for_test(&[[80, 16, z], [560, 16, z]], 1, true)
            .unwrap();
    }
    let route = [[276, 16, 165], [276, 16, 444]];
    let cmd = Command::BuildRail {
        waypoints: [route[0], route[1], [0; 3]],
        count: 2,
        lanes: 1,
        allied: true,
        prebuilt: false,
    };
    let defaults = r.rail_tuning().clone();
    for (kind, issue) in [
        (0, EdgeLimit),
        (1, SectionLimit),
        (2, NodeLimit),
        (3, Unavailable),
    ] {
        let n = r.rails.as_mut().unwrap();
        n.tuning = defaults.clone();
        match kind {
            0 => n.tuning.max_edges = 4, // two host splits plus the new edge would need five
            1 => n.tuning.max_sections = n.sections.iter().flatten().count() + 2,
            2 => n.tuning.max_nodes = 5,
            _ => {
                n.sections
                    .iter_mut()
                    .flatten()
                    .find(|s| s.edge == 1)
                    .unwrap()
                    .state = SectionState::Damaged;
            }
        }
        let before = r.state_hash();
        assert_eq!(r.rail_preview(&route, 1).issue, Some(issue));
        assert_eq!(r.execute_command(cmd.clone()), Outcome::Rejected);
        assert_eq!(r.state_hash(), before);
        let net = r.rails.as_ref().unwrap();
        assert_eq!(net.edges.iter().flatten().count(), 2);
        assert_eq!(net.nodes.iter().flatten().count(), 4);
    }
    let n = r.rails.as_mut().unwrap();
    n.sections
        .iter_mut()
        .flatten()
        .find(|s| s.edge == 1)
        .unwrap()
        .state = SectionState::Operational;
    assert_eq!(r.rail_preview(&route, 1).issue, None);
    assert_eq!(r.execute_command(cmd), Outcome::Applied);
    let n = r.rails.as_ref().unwrap();
    assert_eq!(n.edges.iter().flatten().count(), 5);
    assert_eq!(
        n.nodes
            .iter()
            .flatten()
            .filter(|n| n.edges.len() == 3)
            .count(),
        2
    );
}

#[test]
fn rail_preview_splits_an_approach_without_erasing_the_curve_or_far_leg() {
    use super::rail::{RailPlanIssue, TrackFault};
    use fx::rail::TrackCurve;
    let mut r = flat_rail_range([1152, 128, 1152], vec![], vec![]);
    let route = [[112, 16, 288], [864, 16, 288], [864, 16, 920]];
    r.add_prebuilt_rail_for_test(&route, 1, true).unwrap();
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let old = r
        .rails
        .as_ref()
        .unwrap()
        .edges
        .iter()
        .flatten()
        .next()
        .unwrap()
        .curves
        .clone();
    assert!(matches!(
        old.as_slice(),
        [
            TrackCurve::Line { .. },
            TrackCurve::Arc { .. },
            TrackCurve::Line { .. }
        ]
    ));
    let with_arc = |r: &BlastRange| {
        r.rails
            .as_ref()
            .unwrap()
            .edges
            .iter()
            .flatten()
            .flat_map(|e| e.curves.iter().copied())
            .filter(|c| matches!(c, TrackCurve::Arc { .. }))
            .collect::<Vec<_>>()
    };
    let mut replica = BlastRange::restore(cfg.clone(), &r.snapshot()).unwrap();
    replica.set_replica_mode(true);
    let mut frame = super::published_frame::PublishedSimFrame::new();
    let old_hash = r.state_hash();
    let loopback = [[95, 16, 288], [480, 16, 616], [130, 16, 288]];
    assert_eq!(
        r.rail_preview(&loopback, 1).issue,
        Some(RailPlanIssue::Geometry(TrackFault::Loop))
    );
    assert_eq!(r.state_hash(), old_hash);
    for (branch, joint) in [
        ([[360, 16, 299], [360, 16, 616]], [360, 16, 288]),
        ([[877, 16, 736], [520, 16, 736]], [864, 16, 736]),
    ] {
        r.export_published_frame(&mut frame);
        replica.apply_published_frame(&mut frame);
        let q = r.rail_preview(&branch, 1);
        let copy = replica.rail_preview(&branch, 1);
        assert_eq!(q.issue, None);
        assert_eq!(q.issue, copy.issue);
        assert_eq!(q.samples, copy.samples);
        assert_eq!(q.cost_iu, copy.cost_iu);
        assert_eq!(q.samples[0].pos, joint.map(Fx::from_int));
        assert_eq!(
            r.execute_command(Command::BuildRail {
                waypoints: [branch[0], branch[1], [0; 3]],
                count: 2,
                lanes: 1,
                allied: true,
                prebuilt: false,
            }),
            Outcome::Applied
        );
        let net = r.rails.as_ref().unwrap();
        let n = net.nodes.iter().flatten().find(|n| n.pos == joint).unwrap();
        assert_eq!(n.edges.len(), 3);
        for id in &n.edges {
            let table = &net.chord_luts[id];
            assert!(
                table[0].pos == q.samples[0].pos || table.last().unwrap().pos == q.samples[0].pos
            );
        }
        assert_eq!(with_arc(&r), vec![old[1]]);
        assert_eq!(
            BlastRange::restore(cfg.clone(), &r.snapshot())
                .unwrap()
                .state_hash(),
            r.state_hash()
        );
    }
    assert!(r
        .rails
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .flatten()
        .any(|n| n.pos == route[2] && n.edges.len() == 1));
}

#[test]
fn rail_traction_wagon_keeps_orders_and_can_roll_downhill_or_coast() {
    use super::rail::{RailTractionIssue::NoLoco, SectionState};
    let mut r = flat_rail_range([1024, 128, 512], vec![], vec![]);
    r.add_prebuilt_rail_for_test(&[[100, 16, 320], [900, 16, 320]], 1, true).unwrap();
    let id = r.spawn_rail_train_at(
        true, 1, 0, Fx::from_int(400), 1, &[(RangeUnitKind::RailWagon, 1, 2)],
    ).unwrap();
    let i = usize::from(id);
    assert_eq!(r.rail_traction_issue(u16::MAX), None);
    assert_eq!(r.rail_traction_issue(id), Some(NoLoco));
    assert_eq!(
        r.execute_command(Command::DispatchTrain { train: id, target_edge: 0, target_s: 650 }),
        Outcome::Applied
    );
    r.step_rails(&mut [], &mut Vec::new());
    let t = r.rails.as_ref().unwrap().trains[i].as_ref().unwrap();
    assert_eq!((t.state, t.vel), (TrainState::Moving, Fx::ZERO));
    let before = r.state_hash();
    assert_eq!(r.rail_traction_issue(id), Some(NoLoco));
    assert_eq!(r.state_hash(), before);
    assert_eq!(r.build_replica().unwrap().rail_traction_issue(id), Some(NoLoco));

    // Isolate the signed grade from construction policy. The dispatch turns
    // the wagon to face down a 3% grade. Flood drag still exceeds gravity.
    let net = r.rails.as_mut().unwrap();
    for sample in std::sync::Arc::make_mut(&mut net.chord_luts).get_mut(&0).unwrap() {
        sample.tangent[1] = Fx::from_ratio(3, 100);
    }
    for section in net.sections.iter_mut().flatten() {
        section.state = SectionState::Flooded;
    }
    assert_eq!(r.rail_traction_issue(id), Some(NoLoco));
    assert_eq!(
        r.execute_command(Command::DispatchTrain { train: id, target_edge: 0, target_s: 120 }),
        Outcome::Applied
    );
    assert_eq!(r.rail_traction_issue(id), Some(NoLoco));
    r.step_rails(&mut [], &mut Vec::new());
    assert_eq!(r.rails.as_ref().unwrap().trains[i].as_ref().unwrap().vel, Fx::ZERO);
    for section in r.rails.as_mut().unwrap().sections.iter_mut().flatten() {
        section.state = SectionState::Operational;
    }
    assert_eq!(r.rail_traction_issue(id), None);
    r.step_rails(&mut [], &mut Vec::new());
    let net = r.rails.as_mut().unwrap();
    let vel = net.trains[i].as_ref().unwrap().vel;
    assert!(vel > Fx::ZERO && vel.to_int_trunc() == 0);
    for sample in std::sync::Arc::make_mut(&mut net.chord_luts).get_mut(&0).unwrap() {
        sample.tangent[1] = Fx::ZERO;
    }
    assert_eq!(r.rail_traction_issue(id), None, "still rolling on flat ground");
}

#[test]
fn rail_traction_counts_every_motor_and_recovers_without_redispatch() {
    use super::rail::RailTractionIssue::{Engine, Insufficient, Power};
    let mut r = flat_rail_range([1024, 128, 512], vec![], vec![]);
    r.add_prebuilt_rail_for_test(&[[100, 16, 320], [900, 16, 320]], 2, true).unwrap();
    let id = r.spawn_rail_train_at(
        true, 2, 0, Fx::from_int(350), 1, &[(RangeUnitKind::RailLoco, 2, 2)],
    ).unwrap();
    let i = usize::from(id);
    let motor = r.rails.as_ref().unwrap().trains[i].as_ref().unwrap().cars[0].unit_id;
    let draw = 2 * r.rail_tuning().loco_power_per_tick;
    let mut slots = vec![None; r.units.len()];
    let base = (0..r.units.len())
        .find(|&u| r.units[u].kind == RangeUnitKind::Base && r.allied(u))
        .unwrap();
    for (uid, slot) in slots.iter_mut().enumerate() {
        if !r.allied(uid) {
            *slot = Some((draw + 500, 0));
        }
    }
    slots[base] = Some((draw + 19, 20));
    r.economic_power = Some((r.tick, slots));
    assert_eq!(
        r.execute_command(Command::DispatchTrain { train: id, target_edge: 0, target_s: 650 }),
        Outcome::Applied
    );
    assert_eq!(r.rail_traction_issue(id), Some(Power));
    assert_eq!(r.build_replica().unwrap().rail_traction_issue(id), Some(Power));
    r.step_rails(&mut [], &mut Vec::new());
    assert_eq!(r.rails.as_ref().unwrap().trains[i].as_ref().unwrap().vel, Fx::ZERO);
    r.units[motor].status.engine = false;
    assert_eq!(r.rail_traction_issue(id), Some(Engine));
    r.units[motor].status.engine = true;
    r.economic_power.as_mut().unwrap().1[base] = Some((draw + 20, 20));
    assert_eq!(r.rail_traction_issue(id), None);

    // A weak powered engine bank still cannot pull 40+ tonnes at 7% grade
    // against a 200 permille rolling resistance.
    let net = r.rails.as_mut().unwrap();
    let stock = net.tuning.clone();
    net.tuning.loco_tractive_kn = 50;
    net.tuning.rolling_drag_permille = 200;
    for sample in std::sync::Arc::make_mut(&mut net.chord_luts).get_mut(&0).unwrap() {
        sample.tangent[1] = Fx::from_ratio(7, 100);
    }
    assert_eq!(r.rail_traction_issue(id), Some(Insufficient));
    r.step_rails(&mut [], &mut Vec::new());
    let net = r.rails.as_mut().unwrap();
    assert_eq!(net.trains[i].as_ref().unwrap().vel, Fx::ZERO);
    net.tuning = stock;
    assert_eq!(r.rail_traction_issue(id), None);
    r.step_rails(&mut [], &mut Vec::new());
    assert!(r.rails.as_ref().unwrap().trains[i].as_ref().unwrap().vel > Fx::ZERO);
}

#[test]
fn rail_pass_through_stop_replans_and_reverses_instead_of_stalling() {
    let mut r = flat_rail_range([1024, 128, 512], vec![], vec![]);
    let edge = r
        .add_prebuilt_rail_for_test(&[[64, 16, 256], [960, 16, 256]], 1, true)
        .unwrap();
    let tid = r
        .spawn_rail_train_at(true, 1, edge, Fx::from_int(200), 1, &[(RangeUnitKind::RailLoco, 1, 2)])
        .unwrap();
    assert_eq!(
        r.execute_command(Command::AppendRailStop {
            train: tid,
            edge,
            s: 520,
            action: 3, // WaitMode::Pass
        }),
        Outcome::Applied
    );
    let mut reversed = false;
    for _ in 0..400 {
        r.step_rails(&mut [], &mut Vec::new());
        let t = r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap();
        if t.dir < 0 {
            reversed = true;
            break;
        }
    }
    assert!(reversed, "PassThrough stop must replan and reverse toward the return stop");
    let mut returned = false;
    for _ in 0..400 {
        r.step_rails(&mut [], &mut Vec::new());
        let t = r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap();
        if t.dir < 0 && t.s <= Fx::from_int(240) {
            returned = true;
            break;
        }
    }
    assert!(returned, "train must actually travel back to the return stop after PassThrough");
}

#[test]
fn rail_stationary_train_on_broken_track_allows_repair_and_recovers() {
    use super::rail::{SectionState, TrainState};
    let mut r = flat_rail_range([640, 128, 512], vec![], vec![]);
    let edge = r
        .add_prebuilt_rail_for_test(&[[64, 16, 256], [560, 16, 256]], 1, true)
        .unwrap();
    let tid = r
        .spawn_rail_train_at(true, 1, edge, Fx::from_int(240), 1, &[(RangeUnitKind::RailLoco, 1, 2)])
        .unwrap();
    // Break the section under the stopped train.
    {
        let net = r.rails.as_mut().unwrap();
        for sid in net.edges[usize::from(edge)].as_ref().unwrap().sections.clone() {
            net.sections[sid as usize].as_mut().unwrap().state = SectionState::Broken;
        }
    }
    r.step_rails(&mut [], &mut Vec::new());
    assert_eq!(
        r.rails.as_ref().unwrap().trains[usize::from(tid)].as_ref().unwrap().state,
        TrainState::Idle
    );
    assert_eq!(
        r.execute_command(Command::RepairRail { edge }),
        Outcome::Applied,
        "stopped train on broken track must not permanently deadlock repair"
    );
}

#[test]
fn rail_demolition_preserves_selected_switch_branch() {
    let mut r = flat_rail_range([1024, 128, 1024], vec![], vec![]);
    let e0 = r
        .add_prebuilt_rail_for_test(&[[512, 16, 512], [128, 16, 512]], 1, true)
        .unwrap();
    let e1 = r
        .add_prebuilt_rail_for_test(&[[512, 16, 512], [896, 16, 512]], 1, true)
        .unwrap();
    let e2 = r
        .add_prebuilt_rail_for_test(&[[512, 16, 512], [512, 16, 128]], 1, true)
        .unwrap();
    let _e3 = r
        .add_prebuilt_rail_for_test(&[[512, 16, 512], [512, 16, 896]], 1, true)
        .unwrap();
    let hub = r
        .rails
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .enumerate()
        .find_map(|(i, n)| n.as_ref().filter(|n| n.edges.len() == 4).map(|_| i as u16))
        .expect("4-way hub node");
    {
        let node = r.rails.as_mut().unwrap().nodes[usize::from(hub)].as_mut().unwrap();
        let target_idx = node.edges.iter().position(|&e| e == e1).unwrap() as u8;
        node.switch_target = target_idx;
    }
    assert_eq!(
        r.execute_command(Command::DemolishRail { edge: e0 }),
        Outcome::Applied
    );
    let node = r.rails.as_ref().unwrap().nodes[usize::from(hub)].as_ref().unwrap();
    let selected = node.edges[usize::from(node.switch_target)];
    assert_eq!(selected, e1, "demolishing an earlier edge must not silently shift switch_target");
    assert!(node.edges.contains(&e2));
}

#[test]
fn rail_untrusted_snapshot_rejects_huge_unit_id_without_oom() {
    use fx::blob::{Blob, Scan};
    use super::rail::{CarRole, SavedRailEnvelope, Train, TrainCar, TrainState};
    let mut r = flat_rail_range([640, 128, 512], vec![], vec![]);
    let edge = r
        .add_prebuilt_rail_for_test(&[[64, 16, 256], [560, 16, 256]], 1, true)
        .unwrap();
    let mut net = r.rails.clone().unwrap();
    net.trains.push(Some(Train {
        id: 0,
        allied: true,
        lanes: 1,
        lane_offset: 0,
        cars: vec![TrainCar {
            unit_id: u32::MAX as usize,
            role: CarRole::Locomotive,
            length_cells: 136,
            side_locos: 1,
            lanes_w: 1,
            len_slots: 2,
            offset_s: Fx::ZERO,
            cargo: None,
            mounted: Vec::new(),
        }],
        edge,
        s: Fx::from_int(200),
        dir: 1,
        vel: Fx::ZERO,
        target_vel: Fx::ZERO,
        route: Vec::new(),
        route_cursor: 0,
        schedule: Vec::new(),
        stop_cursor: 0,
        dwell_ticks: 0,
        state: TrainState::Idle,
        brace_ticks: 0,
        total_mass_tons: 60,
        trail: Vec::new(),
    }));
    let mut blob = Blob::new();
    net.save_envelope(&mut blob, &[], &[], &[]);
    let mut scan = Scan::new(&blob.v);
    assert_eq!(scan.u32(), super::rail::ENVELOPE_TAG);
    assert!(
        SavedRailEnvelope::read(&mut scan, modding::rail::RailTuning::stock()).is_none(),
        "malformed u32::MAX unit_id must be rejected cleanly during decode before cache allocation"
    );
}

#[test]
fn rail_retired_train_releases_lookahead_reservation_for_snapshot_restore() {
    let mut r = flat_rail_range([1024, 128, 512], vec![], vec![]);
    let e0 = r
        .add_prebuilt_rail_for_test(&[[64, 16, 256], [480, 16, 256]], 1, true)
        .unwrap();
    let e1 = r
        .add_prebuilt_rail_for_test(&[[480, 16, 256], [960, 16, 256]], 1, true)
        .unwrap();
    let tid = r
        .spawn_rail_train_at(true, 1, e0, Fx::from_int(320), 1, &[(RangeUnitKind::RailLoco, 1, 2)])
        .unwrap();
    // Simulate a lookahead signal reservation on the next edge `e1` when the train dies on `e0`.
    {
        let net = r.rails.as_mut().unwrap();
        let reserved = net.edges[usize::from(e1)]
            .as_mut()
            .unwrap()
            .reserve_lanes(tid, 0, 1);
        assert!(reserved);
    }
    let car_uid = r.rails.as_ref().unwrap().trains[usize::from(tid)]
        .as_ref()
        .unwrap()
        .cars[0]
        .unit_id;
    r.units[car_uid].status.alive = false;
    r.step_rails(&mut [], &mut Vec::new());
    let net = r.rails.as_ref().unwrap();
    assert!(net.trains[usize::from(tid)].is_none());
    assert!(
        net.edges[usize::from(e1)]
            .as_ref()
            .unwrap()
            .lane_reservations
            .iter()
            .all(|slot| *slot != Some(tid)),
        "retiring a train must release lookahead reservations on all edges"
    );
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
    let restored = BlastRange::restore(cfg, &r.snapshot())
        .expect("snapshot after train retirement with lookahead reservation must restore cleanly");
    assert_eq!(restored.state_hash(), r.state_hash());
}

#[test]
fn rail_replica_rejects_narrow_and_broken_dispatch_and_depot_waits_on_broken_edge() {
    use super::rail::SectionState;
    let mut r = flat_rail_range([1024, 128, 512], vec![], vec![]);
    let wide = r
        .add_prebuilt_rail_for_test(&[[64, 16, 256], [480, 16, 256]], 2, true)
        .unwrap();
    let narrow = r
        .add_prebuilt_rail_for_test(&[[480, 16, 256], [960, 16, 256]], 1, true)
        .unwrap();
    let tid = r
        .spawn_rail_train_at(true, 2, wide, Fx::from_int(380), 1, &[(RangeUnitKind::RailLoco, 2, 2)])
        .unwrap();
    let mut replica = r.build_replica().unwrap();
    // 2-lane train cannot dispatch onto 1-lane edge on either authority or replica.
    let cmd = Command::DispatchTrain { train: tid, target_edge: narrow, target_s: 160 };
    assert_eq!(replica.execute_command(cmd.clone()), Outcome::Rejected);
    assert_eq!(r.execute_command(cmd), Outcome::Rejected);
    // Depot delivery on a Broken edge must wait instead of spawning rolling stock on broken track.
    let depot = r
        .place_sandbox_unit(RangeUnitKind::RailDepot, true, [180, 16, 256], 0)
        .unwrap();
    assert_eq!(
        r.execute_command(Command::QueueRailCar {
            depot,
            kind: RangeUnitKind::RailWagon,
            train: None,
            lanes_w: 1,
            len_slots: 2,
        }),
        Outcome::Queued
    );
    {
        let net = r.rails.as_mut().unwrap();
        for sid in net.edges[usize::from(wide)].as_ref().unwrap().sections.clone() {
            net.sections[sid as usize].as_mut().unwrap().state = SectionState::Broken;
        }
        let d = net.depots.iter_mut().find(|d| d.unit_id == depot).unwrap();
        d.queue[0].ticks_left = 1;
    }
    let trains_before = r.rails.as_ref().unwrap().trains.iter().flatten().count();
    r.step_rail_depots();
    let trains_after = r.rails.as_ref().unwrap().trains.iter().flatten().count();
    assert_eq!(trains_after, trains_before, "depot must not spawn onto broken track");
    assert_eq!(
        r.rails.as_ref().unwrap().depots.iter().find(|d| d.unit_id == depot).unwrap().queue.len(),
        1
    );
}
