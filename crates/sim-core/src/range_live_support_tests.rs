use super::*;
use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};

struct Ground(Arc<AtomicUsize>);
impl voxel::Generator for Ground {
    fn material(&self,_:u32,y:u32,_:u32)->u16 {self.0.fetch_add(1,Ordering::Relaxed);u16::from(y<16)}
    fn uniform_box(&self,min:[u32;3],max:[u32;3])->Option<u16> {if max[1]<=16 {Some(1)}else if min[1]>=16 {Some(0)}else{None}}
}

#[test]
fn motor_floor_and_support_memos_keep_exact_keys_and_drop_phase_state() {
    use std::cell::Cell;
    let calls=Cell::new(0);
    let floor=MotorFloorMemo::default();
    for x in [Fx::from_ratio(-7,8),Fx::from_ratio(-1,8)] {
        assert_eq!(floor.at_cell(x,x,||{calls.set(calls.get()+1);(Fx::from_int(16),true)}),Fx::from_int(16));
    }
    assert_eq!(calls.get(),1,"a proven clean integer column shares fractional probes");
    let exact=MotorFloorMemo::default();
    for x in [Fx::from_ratio(1,4),Fx::from_ratio(3,4)] {
        assert_eq!(exact.at_cell(x,x,||{calls.set(calls.get()+1);(x,false)}),x);
    }
    assert_eq!(calls.get(),3,"occupied columns retain exact sub-cell keys");
    let memo=MotorSupportMemo::default();let reads=Cell::new(0);
    for x in [0,128,0,128] {
        let value=memo.at([Fx::from_int(x),Fx::ZERO],0,||{reads.set(reads.get()+1);[Fx::from_int(x);4]});
        assert_eq!(value,[Fx::from_int(x);4]);
    }
    assert_eq!(reads.get(),2,"both ways survive a colliding support-floor key");
    memo.at([Fx::ZERO;2],1,||{reads.set(reads.get()+1);[Fx::ONE;4]});
    assert_eq!(reads.get(),3,"heading belongs to the exact support key");
    let fresh=MotorFloorMemo::default();
    assert_eq!(fresh.at_cell(Fx::from_ratio(-1,8),Fx::from_ratio(-1,8),||(Fx::from_int(17),true)),Fx::from_int(17));
}

#[test]
fn motor_surface_memo_refreshes_same_height_source_after_a_phase_boundary() {
    use nav::vehicle::support::Surface;
    let mut world=World::new(128,64,128,4096,Box::new(Ground(Arc::new(AtomicUsize::new(0)))));
    let sample=|world:&World| {
        let mut probe=nav::vehicle::Probe::new(world);
        let cell=std::cell::RefCell::new(&mut probe);let memo=MotorSurface::new(&cell);
        let a=memo.sample(Fx::from_ratio(257,4),Fx::from_int(16),Fx::from_ratio(257,4));
        let b=memo.sample(Fx::from_ratio(259,4),Fx::from_int(40),Fx::from_ratio(259,4));
        assert_eq!(a,b,"clean terrain is independent of fractional position and query height");a
    };
    let before=sample(&world);world.queue_edit(voxel::Edit::put(64,15,64,2));world.flush();
    let after=sample(&world);assert_eq!(after.height,before.height);assert_ne!(after.source,before.source);
}
#[test]
fn support_quiet_and_unrelated_events_do_no_sole_queries_and_ready_restores() {
    let reads=Arc::new(AtomicUsize::new(0));let world=World::new(2048,512,2048,65536,Box::new(Ground(reads.clone())));
    let body=voxel::unit::spider();let mut m=Motion::new([1024,16,1024],modding::range::RangeUnitKind::Spider,&body);
    let rubble=nav::vehicle::Rubble::new();let quiet=nav::vehicle::Changed::default();m.enabled=true;
    for tick in 0..8 {m.step(&world,&body,true,true,crate::mobility::Mobility::intact(true),&[],tick,98,&rubble,&quiet);}
    assert!(m.feet.iter().all(|f|f.ready()));
    reads.store(0,Ordering::Relaxed);
    m.refresh_footing(&world,&rubble,&body,Some(&quiet));assert_eq!(reads.load(Ordering::Relaxed),0);
    let mut far=quiet.clone();far.column(32,32);
    m.refresh_footing(&world,&rubble,&body,Some(&far));assert_eq!(reads.load(Ordering::Relaxed),0);
    let contact=m.feet[0].contact.unwrap();let mut near=quiet.clone();near.column(contact.pos.x.to_int_trunc(),contact.pos.z.to_int_trunc());
    m.refresh_footing(&world,&rubble,&body,Some(&near));
    let queries=reads.load(Ordering::Relaxed);assert!(queries>0 && queries<=m.rigs.iter().map(|r|r.sole.probes().len()).sum::<usize>());
    let mut bytes=Blob::new();m.save(&mut bytes);
    let mut copy=Motion::new([1024,16,1024],modding::range::RangeUnitKind::Spider,&body);
    assert!(copy.load(&mut Scan::new(&bytes.v)));assert_eq!(m.feet,copy.feet);
    for tick in 8..25 {
        for motion in [&mut m,&mut copy] {motion.step(&world,&body,true,true,crate::mobility::Mobility::intact(true),&[],tick,98,&rubble,&quiet);}
        let mut a=Blob::new();m.save(&mut a);let mut b=Blob::new();copy.save(&mut b);assert_eq!(a.v,b.v);
    }
}

#[test]
fn support_real_carrier_events_keep_world_anchors_and_restore_through_recovery() {
    use crate::gait::{Readiness,SupportReason};
    use nav::vehicle::support::Sources;
    let world=World::new(2048,512,2048,65536,Box::new(Ground(Arc::new(AtomicUsize::new(0)))));
    let body=voxel::unit::commander();let mut debris=crate::burst::Bursts::default();
    let up=[V3::new(Fx::ONE,Fx::ZERO,Fx::ZERO),V3::UP,V3::new(Fx::ZERO,Fx::ZERO,Fx::ONE)];
    for dx in [-40,0,40] {for dz in [-40,0,40] {
        let id=77+debris.fragments.len() as u64;
        debris.fragments.push(crate::burst::Fragment {id,position:V3::new(Fx::from_int(1024+dx),Fx::from_ratio(359,10),Fx::from_int(1024+dz)),
            velocity:V3::ZERO,material:1,paint:None,mm:1000,basis:up,mass_g:1,count:64,shape:u64::MAX,side:4,chunk:None,held:0,resting:true});
    }}
    let gather=|d:&crate::burst::Bursts|d.rubble_with_scratch(&world,&[],&[],&mut crate::burst::RubbleScratch::default(),&|_,_|{});
    let stable=gather(&debris);let quiet=nav::vehicle::Changed::default();
    let mut original=Motion::new([1024,56,1024],modding::range::RangeUnitKind::Commander,&body);original.enabled=true;
    for tick in 0..8 {original.step(&world,&body,true,true,crate::mobility::Mobility::intact(true),&[],tick,98,&stable,&quiet);}
    assert!(original.feet.iter().all(|f|f.ready() && f.support.source.is_some_and(|s|s.kind==1 && s.id>=77 && s.id<86)));
    let mut bytes=Blob::new();original.save(&mut bytes);let start=bytes.v;
    for event in 0..4 {
        for (i,f) in debris.fragments.iter_mut().enumerate() {
            f.id=77+i as u64;f.shape=u64::MAX;f.count=64;f.resting=true;f.velocity=V3::ZERO;
            match event {0=>{f.resting=false;f.velocity.x=Fx::ONE;},2=>f.id+=100,
                3=>{f.shape&=!(1|(1u64<<63));f.count=62;},_=>{}}
        }
        let expected=match event {0=>SupportReason::Moving,1|2=>SupportReason::Removed,_=>SupportReason::SourceChanged};
        let mut next=if event==1 {nav::vehicle::Rubble::new().with_sources(Sources::new(vec![]))}else{gather(&debris)};
        if event==2 {assert_eq!(stable,next,"same-height replacement");}
        let mut changed=quiet.clone();stable.sources().changes(next.sources(),&mut changed);
        next.set_support_changes(changed.clone());
        let nav_changed=if stable==next {quiet.clone()}else{changed};
        let mut m=Motion::new([1024,56,1024],modding::range::RangeUnitKind::Commander,&body);
        assert!(m.load(&mut Scan::new(&start)));let before=m.feet.iter().map(|f|f.contact).collect::<Vec<_>>();
        m.invalidate_ground(Some(&nav_changed));m.refresh_footing(&world,&next,&body,Some(&nav_changed));
        next.set_support_changes(quiet.clone()); // A delivered source event lasts one phase.
        for (i,foot) in m.feet.iter().enumerate() {
            assert_eq!(foot.contact,before[i],"source event moved ankle {event}/{i}");
            assert_eq!(foot.support.reason,expected,"event {event}/{i}: {:?}",foot.support);
            assert_eq!(foot.support.readiness,if event==3 {Readiness::Ready}else{Readiness::Rejected});
        }
        let mut bytes=Blob::new();m.save(&mut bytes);
        let mut copy=Motion::new([1024,56,1024],modding::range::RangeUnitKind::Commander,&body);
        assert!(copy.load(&mut Scan::new(&bytes.v)));assert_eq!(m.feet,copy.feet);
        // Wake and removal keep their rejected reason through a saved recovery;
        // replacement can subsequently earn a new Ready proof on the new ID.
        for tick in 8..50 {
            for motion in [&mut m,&mut copy] {motion.step(&world,&body,true,true,crate::mobility::Mobility::intact(true),&[],tick,98,&next,&quiet);}
            let mut a=Blob::new();m.save(&mut a);let mut b=Blob::new();copy.save(&mut b);assert_eq!(a.v,b.v,"event {event}, tick {tick}");
            if event==0 {assert!(!m.feet.iter().any(|f|f.ready() && f.support.source.is_some_and(|s|s.kind==1)),"moving carrier admitted weight");}
        }
        if event>=2 {assert!(m.feet.iter().all(|f|f.ready()),"event {event} never regained Ready");}
        if event==1 {assert!(m.feet.iter().all(|f|f.ready() && f.support.source.is_some_and(|s|s.kind==0)),"removed carrier did not recover onto terrain");}
    }
}

#[test]
fn support_terrain_content_revision_changes_at_the_same_height() {
    let mut world=World::new(2048,512,2048,65536,Box::new(Ground(Arc::new(AtomicUsize::new(0)))));
    let body=voxel::unit::commander();let mut m=Motion::new([1024,16,1024],modding::range::RangeUnitKind::Commander,&body);
    let rubble=nav::vehicle::Rubble::new();let quiet=nav::vehicle::Changed::default();m.enabled=true;
    for tick in 0..8 {m.step(&world,&body,true,true,crate::mobility::Mobility::intact(true),&[],tick,98,&rubble,&quiet);}
    let old=m.feet[0].clone();assert!(old.ready());let c=old.contact.unwrap();let axes=c.axes();let mut dirty=quiet.clone();
    let mut saved=Blob::new();m.save(&mut saved);
    for p in m.rigs[0].sole.probes() {
        let at=c.pos.add(axes[0].scale(p.x)).add(axes[1].scale(p.y)).add(axes[2].scale(p.z));
        let (x,z)=(at.x.to_int_trunc(),at.z.to_int_trunc());
        world.queue_edit(voxel::Edit{x:x as u32,y:15,z:z as u32,mat:3,by:voxel::NOBODY});dirty.column(x,z);
    }
    world.flush();m.invalidate_ground(Some(&dirty));m.refresh_footing(&world,&rubble,&body,Some(&dirty));
    assert!(m.feet[0].ready());assert_eq!(m.feet[0].contact,old.contact);
    assert_ne!(m.feet[0].support.signature,old.support.signature);
    assert_eq!(m.feet[0].support.reason,crate::gait::SupportReason::SourceChanged);
    // A caller restoring a Motion may have no old dirty pages. Saved Ready
    // is still evidence from the old world, and must be checked before XY.
    let mut restored=Motion::new([1024,16,1024],modding::range::RangeUnitKind::Commander,&body);
    assert!(restored.load(&mut Scan::new(&saved.v)));
    assert_eq!(restored.feet[0].support,old.support);
    restored.step(&world,&body,true,true,crate::mobility::Mobility::intact(true),&[],8,98,&rubble,&quiet);
    assert!(restored.feet[0].ready());assert_eq!(restored.feet[0].contact,old.contact);
    assert_eq!(restored.feet[0].support,m.feet[0].support,"restore inherited the old same-height material proof");
}

struct PartialGround {lo:[u32;2],hi:[u32;2],keep:[u32;2]}
impl voxel::Generator for PartialGround {
    fn material(&self,x:u32,y:u32,z:u32)->u16 {
        let in_hole=(self.lo[0]..=self.hi[0]).contains(&x) && (self.lo[1]..=self.hi[1]).contains(&z) && [x,z]!=self.keep;
        u16::from(y<16 && !in_hole)
    }
}
#[test]
fn support_biped_does_not_lift_the_last_ready_foot_for_a_pending_partial_sole() {
    let world=World::new(2048,512,2048,65536,Box::new(Ground(Arc::new(AtomicUsize::new(0)))));
    let body=voxel::unit::commander();let mut m=Motion::new([1024,16,1024],modding::range::RangeUnitKind::Commander,&body);
    let rubble=nav::vehicle::Rubble::new();let quiet=nav::vehicle::Changed::default();m.enabled=true;
    for tick in 0..8 {m.step(&world,&body,true,true,crate::mobility::Mobility::intact(true),&[],tick,98,&rubble,&quiet);}
    assert!(m.feet.iter().all(|f|f.ready()));let root=m.frame(&body);let profile=m.terrain_capability();
    let gait=crate::gait::Gait::of(m.chassis.gait.as_ref().unwrap());
    let probe=std::cell::RefCell::new(nav::vehicle::Probe::new(&world));
    let floor=|x,z|probe.borrow_mut().foot_floor(x,z);
    let mut chosen=None;
    for phase in 0..8 {
        let stance=crate::gait::Stance{grounded:true,root:&root,head:m.drive.head,phase:phase*angle::FULL/8,
            lift_scale:Fx::ONE,linear:V3::new(Fx::ONE,Fx::ZERO,Fx::ZERO),angular:0,cycles:Fx::from_ratio(1,10),gait:&gait,floor:&floor};
        let mut feet=m.feet.clone();
        Motion::advance_walking_feet(&m.rigs,&mut feet,&m.legs_lost,&m.legs_buckled,&stance,true,profile.min_support_pct,true,true,
            Motion::walking_spread(&root),m.fold_milli,m.guided_biped(&body),None,&probe,profile);
        if let Some(outgoing)=feet.iter().position(|f|!f.planted()) {chosen=Some((stance,outgoing));break;}
    }
    let (stance,outgoing)=chosen.expect("real rig must request a lift in the control case");let pending=1-outgoing;
    let c=m.feet[pending].contact.unwrap();let axes=c.axes();
    let points=m.rigs[pending].sole.probes().iter().map(|p| {
        let at=c.pos.add(axes[0].scale(p.x)).add(axes[1].scale(p.y)).add(axes[2].scale(p.z));
        [at.x.to_int_trunc() as u32,at.z.to_int_trunc() as u32]
    }).collect::<Vec<_>>();
    let lo=std::array::from_fn(|a|points.iter().map(|p|p[a]).min().unwrap());let hi=std::array::from_fn(|a|points.iter().map(|p|p[a]).max().unwrap());
    let partial=World::new(2048,512,2048,65536,Box::new(PartialGround{lo,hi,keep:points[0]}));
    let partial=std::cell::RefCell::new(nav::vehicle::Probe::new(&partial));
    let mut feet=m.feet.clone();feet[pending].support.readiness=crate::gait::Readiness::Pending;
    let old=feet[outgoing].contact;
    Motion::advance_walking_feet(&m.rigs,&mut feet,&m.legs_lost,&m.legs_buckled,&stance,true,profile.min_support_pct,true,true,
        Motion::walking_spread(&root),m.fold_milli,m.guided_biped(&body),None,&partial,profile);
    assert!(feet[outgoing].ready());assert_eq!(feet[outgoing].contact,old);
    assert!(!feet[pending].ready());assert_eq!(feet[pending].support.reason,crate::gait::SupportReason::PartialSole);
}


#[test]
fn support_changed_columns_are_invalidated_before_warm_or_prepared_sole_assessment() {
    for (kind,body) in [(modding::range::RangeUnitKind::Strider,voxel::unit::strider()),
        (modding::range::RangeUnitKind::Spider,voxel::unit::spider())] {
    let mut world=World::new(256,128,256,65536,Box::new(Ground(Arc::new(AtomicUsize::new(0)))));
    let mut warm=Motion::new([128,16,128],kind,&body);
    warm.enabled=true;
    let rubble=nav::vehicle::Rubble::new();let quiet=nav::vehicle::Changed::default();
    for tick in 0..8 {warm.step(&world,&body,true,true,crate::mobility::Mobility::intact(true),&[],tick,98,&rubble,&quiet);}
    assert!(warm.feet.iter().all(|f|f.ready()));
    let contact=warm.feet[0].contact.unwrap();let axes=contact.axes();
    let mut probe=nav::vehicle::Probe::for_search(&world,&warm.yielding,std::mem::take(&mut warm.terrain_columns)).with_rubble(&rubble);
    let points:Vec<_>=warm.rigs[0].sole.probes().iter().map(|p|contact.pos.add(axes[0].scale(p.x)).add(axes[1].scale(p.y)).add(axes[2].scale(p.z))).collect();
    for p in &points {assert_eq!(probe.foot_floor(p.x,p.z),Fx::from_int(16));}
    warm.terrain_columns=probe.take_columns();drop(probe);
    let mut saved=Blob::new();warm.save(&mut saved);
    let make=|| {let mut m=Motion::new([128,16,128],kind,&body);assert!(m.load(&mut Scan::new(&saved.v)));m.support_fresh=warm.support_fresh;m};
    let mut fresh=make();let mut prepared=make();prepared.terrain_columns=warm.terrain_columns.clone();
    let mut changed=quiet.clone();
    for p in points {let [x,z]=[p.x.to_int_trunc(),p.z.to_int_trunc()];world.queue_transfer(voxel::Edit::put(x as u32,16,z as u32,3));changed.column(x,z);}
    world.flush_transfers();
    let ground=prepared.prepare_ground(&world,&body,&rubble,&changed);
    for m in [&mut warm,&mut fresh,&mut prepared] {m.refresh_footing(&world,&rubble,&body,Some(&changed));}
    drop(ground);
    assert_eq!(fresh.feet[0].support.reason,crate::gait::SupportReason::Obstructed,"{kind:?}");
    assert_eq!(warm.feet[0],fresh.feet[0],"warm cached columns hid a real surface edit");
    assert_eq!(prepared.feet[0],fresh.feet[0],"prepared and direct support proofs disagree");
    assert_eq!(warm.feet[0].contact.unwrap().pos,contact.pos,"support refresh moved the anchor");
    }
}

#[test]
fn overhead_falling_canopy_does_not_pull_spider_feet_above_knees() {
    use nav::vehicle::support::{Piece, Sources, SupportRef};
    let world = World::new(512, 256, 512, 65536, Box::new(Ground(Arc::new(AtomicUsize::new(0)))));
    let body = voxel::unit::spider();
    let initial = Motion::new([256, 16, 256], modding::range::RangeUnitKind::Spider, &body);
    let top = initial.frame(&body).world([Fx::from_ratio(body.vol.nx as i32, 2),
        Fx::from_int(body.vol.ny as i32), Fx::from_ratio(body.vol.nz as i32, 2)]).y;
    let canopy_y = top.add(Fx::from_int(100));
    let canopy = Piece {
        source: SupportRef { kind: 1, id: 42, content: 1, pose: 1 },
        position: [Fx::from_int(256), canopy_y, Fx::from_int(256)],
        basis: [[Fx::ONE, Fx::ZERO, Fx::ZERO], [Fx::ZERO, Fx::ONE, Fx::ZERO], [Fx::ZERO, Fx::ZERO, Fx::ONE]],
        low: [Fx::from_int(57), canopy_y.sub(Fx::from_int(49)), Fx::from_int(57)],
        high: [Fx::from_int(455), canopy_y.add(Fx::from_int(49)), Fx::from_int(455)],
        centre: [Fx::from_ratio(3, 2), Fx::ZERO, Fx::from_ratio(3, 2)],
        shape: 0x000f_000f_000f_000f,
        side: 4,
        mm: 10000,
        stable: false,
        moving: true,
    };
    let rubble = nav::vehicle::Rubble::new().with_sources(Sources::new(vec![canopy]));
    let mut unbounded = nav::vehicle::Probe::new(&world).with_rubble(&rubble);
    let root = initial.frame(&body);
    let hits = initial.rigs.iter().filter(|rig| {
        let at = root.base.add(root.x.scale(rig.ankle.x)).add(root.y.scale(rig.ankle.y)).add(root.z.scale(rig.ankle.z));
        unbounded.foot_floor(at.x, at.z) > top
    }).count();
    assert!(hits >= initial.rigs.len()/2, "canopy geometry must intercept actual foot rays: {hits}");
    let quiet = nav::vehicle::Changed::default();
    for pilot in [[1, 0], [1, 1]] {
        let mut m = Motion::new([256, 16, 256], modding::range::RangeUnitKind::Spider, &body);
        m.enabled = true;
        m.pilot = Some(pilot);
        let mut travel = Fx::ZERO;
        for tick in 0..80 {
            let was = m.pos;
            m.step(&world, &body, true, true, crate::mobility::Mobility::intact(true), &[], tick, 98, &rubble, &quiet);
            let dx = m.pos[0].sub(was[0]);
            let dz = m.pos[2].sub(was[2]);
            travel = travel.add(dx.mul(dx).add(dz.mul(dz)).sqrt());
            let root = m.frame(&body);
            for (i, (rig, foot)) in m.rigs.iter().zip(&m.feet).enumerate() {
                let Some(c) = foot.contact else { continue; };
                assert!(!foot.ready() || foot.support.source.is_none_or(|s| s.kind != 1),
                    "moving canopy was admitted as a Ready support at tick {tick}");
                let d = c.pos.sub(root.base);
                let local = V3::new(d.dot(root.x), d.dot(root.y), d.dot(root.z));
                let pose = rig.solve_contact(local);
                assert!(pose.ankle.y < pose.knee.y,
                    "overhead canopy pulled leg {i} ankle {:?} above knee {:?} at tick {tick}", pose.ankle.y, pose.knee.y);
            }
        }
        assert!(travel > Fx::from_int(40), "spider stalled under overhead falling canopy: {travel:?}");
    }
}

#[test]
fn foot_obstruction_ceiling_tracks_the_actual_rolled_hip_frame() {
    let body = voxel::unit::spider();
    let mut m = Motion::new([256, 16, 256], modding::range::RangeUnitKind::Spider, &body);
    m.hull.up = V3::new(Fx::from_ratio(3, 5), Fx::from_ratio(4, 5), Fx::ZERO);
    let root = m.frame(&body);
    let expected = m.rigs.iter().map(|r| m.pos[1]
        .sub(r.hip.x.mul(Fx::from_ratio(3, 5))).add(r.hip.y.mul(Fx::from_ratio(4, 5))))
        .max().unwrap();
    let ceiling = m.foot_ceiling(&root);
    assert!(ceiling.sub(expected).abs() < Fx::from_ratio(1, 1000));
    let upright = m.pos[1].add(m.rigs.iter().map(|r| r.hip.y).max().unwrap());
    assert!(ceiling.sub(upright).abs() > Fx::ONE, "fixture must exercise the tilted hip height");
}


#[test]
fn spider_inner_fold_contact_chooses_nearest_reachable_body_height() {
    let world = World::new(512, 256, 512, 65536, Box::new(Ground(Arc::new(AtomicUsize::new(0)))));
    let spider_body = voxel::unit::spider();
    let rubble = nav::vehicle::Rubble::new();
    let quiet = nav::vehicle::Changed::default();
    let mut m = Motion::new([256, 16, 256], modding::range::RangeUnitKind::Spider, &spider_body);
    m.enabled = true;
    m.step(&world, &spider_body, true, true, crate::mobility::Mobility::intact(true), &[], 0, 98, &rubble, &quiet);
    let mut root = m.frame(&spider_body);
    let nominal_y = root.base.y;
    let rig0 = &m.rigs[0];
    let near = rig0.l1.sub(rig0.l2).abs().max(Fx::from_ratio(1, 1000));
    let mut c = m.feet[0].contact.unwrap();
    let hip_world = root.base.add(root.x.scale(rig0.hip.x)).add(root.y.scale(rig0.hip.y)).add(root.z.scale(rig0.hip.z));
    c.pos.x = hip_world.x;
    c.pos.z = hip_world.z;
    c.pos.y = hip_world.y.sub(near.sub(Fx::from_ratio(30, 100)));
    m.feet[0].contact = Some(c);
    let mut hull = m.hull;
    assert!(m.constrain_walking_pose(&spider_body, m.drive.head, m.hull, &m.feet, &mut hull, &mut root));
    let slam = nominal_y.sub(root.base.y).abs();
    assert!(slam <= Fx::from_int(1),
        "inner-sphere contact caused full-bound chassis slam: {:?} world units", slam);
}

fn body_cut_y_for_world_height(mm: u16, world_height: usize) -> usize {
    if world_height == 0 {
        return 0;
    }
    let world_mm = usize::from(voxel::unit::WORLD_MM);
    let cell_mm = usize::from(mm.max(1));
    ((world_height * world_mm + cell_mm / 2) / cell_mm).max(1)
}

fn destroy_unit_above(r: &mut crate::blast::BlastRange, id: usize, cut_y_world: Option<usize>) {
    let root_before = r.units[id].removed.len();
    let seg_before = r.units[id].seg_removed.len();
    {
        let u = &mut r.units[id];
        let cut_y = cut_y_world.map(|h| body_cut_y_for_world_height(u.body.mm, h));
        let nx = usize::from(u.body.vol.nx);
        let ny = usize::from(u.body.vol.ny);
        let nz = usize::from(u.body.vol.nz);
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let cut = cut_y.is_some_and(|cy| y >= cy);
                    if (cut || u.body.part_at(x, y, z) == voxel::Part::Core)
                        && u.body.remove(x, y, z)
                    {
                        u.removed.push([x as u8, y as u8, z as u8]);
                    }
                }
            }
        }
        if cut_y.is_some() {
            for (seg_idx, (seg, gone)) in u.body.segments.iter_mut().zip(u.seg_gone.iter_mut()).enumerate() {
                if *gone {
                    continue;
                }
                let snx = usize::from(seg.body.vol.nx);
                let sny = usize::from(seg.body.vol.ny);
                let snz = usize::from(seg.body.vol.nz);
                for z in 0..snz {
                    for y in 0..sny {
                        for x in 0..snx {
                            if seg.body.remove(x, y, z) {
                                u.seg_removed.push((seg_idx as u8, [x as u8, y as u8, z as u8]));
                            }
                        }
                    }
                }
                *gone = true;
            }
        }
        u.revision = (u.removed.len() + u.seg_removed.len()) as u64;
    }
    r.matter.annihilate_removed(id, &r.units[id], root_before, seg_before);
    r.units[id].refresh_damage(id);
    assert!(!r.units[id].status.alive, "unit {id} must be destroyed");
}

impl crate::blast::BlastRange {
    /// A snapshot derives life and death from remaining connected material.
    pub(in crate::blast) fn destroy_core_for_test(&mut self, slot: usize) {
        destroy_unit_above(self, slot, None);
    }
}

fn make_flat_range_layout(
    size: [i32; 3],
    target_xz: [i32; 2],
    units: Vec<modding::range::RangeUnitDef>,
) -> modding::range::RangeLayout {
    let mut l =
        modding::range::RangeLayout::from_ron(include_str!("../../../data/range-cover.ron"))
            .unwrap();
    l.size = [
        size[0].try_into().unwrap(),
        size[1].try_into().unwrap(),
        size[2].try_into().unwrap(),
    ];
    l.ground_level = 32;
    l.clear_min = [0, 0];
    l.clear_max = [size[0].try_into().unwrap(), size[2].try_into().unwrap()];
    l.blocks.clear();
    l.shields.clear();
    l.mounds.clear();
    l.roads.clear();
    l.course = None;
    l.economy = None;
    l.ready = None;
    l.gun = [48, 100, 48];
    l.target = [
        target_xz[0].try_into().unwrap(),
        31,
        target_xz[1].try_into().unwrap(),
    ];
    l.battle = true;
    l.endless_battle = true;
    l.units = units;
    l
}

fn probe_spider_walk_ready_feet(
    config: modding::explosion::ExplosionConfig,
    size: [i32; 3],
    target_xz: [i32; 2],
    start: [i32; 3],
    goal: [i32; 2],
    stop_x: i32,
) -> Vec<(usize, i32, i32)> {
    use crate::blast::{battle::Order, BlastRange};
    use modding::range::{RangeUnitDef, RangeUnitKind};

    let layout = make_flat_range_layout(
        size,
        target_xz,
        vec![RangeUnitDef {
            kind: RangeUnitKind::Spider,
            at: [
                start[0].try_into().unwrap(),
                start[1].try_into().unwrap(),
                start[2].try_into().unwrap(),
            ],
            allied: true,
            weapon: None,
        }],
    );
    let mut probe = BlastRange::with_layout(config, layout).unwrap();
    probe.set_physics_workers(1);
    probe.set_navigation_workers(1);
    probe.start_free_control().unwrap();
    assert!(probe.battle_order(
        0,
        Order::Move,
        Some([goal[0].try_into().unwrap(), goal[1].try_into().unwrap()]),
    ));

    let mut samples = Vec::new();
    for _ in 0..400 {
        probe.step();
        for (leg, foot) in probe.units[0].motion.feet.iter().enumerate() {
            if !foot.ready() {
                continue;
            }
            let Some(contact) = foot.contact else { continue };
            samples.push((
                leg,
                contact.pos.x.to_int_trunc(),
                contact.pos.z.to_int_trunc(),
            ));
        }
        if probe.units[0].motion.pos[0] > Fx::from_int(stop_x) {
            break;
        }
    }
    samples
}

fn pick_wreck_center_on_ankle_track(
    samples: &[(usize, i32, i32)],
    center_z: i32,
    side: i32,
    pref_x: i32,
    wreck_hx: i32,
    wreck_hz: i32,
) -> [i32; 2] {
    let on_side: Vec<(usize, i32, i32)> = samples
        .iter()
        .copied()
        .filter(|&(_, _, cz)| (cz - center_z) * side > 0)
        .collect();
    assert!(
        !on_side.is_empty(),
        "Spider walk probe recorded no Ready feet on side {side} of z={center_z}"
    );

    let core_hx = (wreck_hx / 2).clamp(8, 24);
    let core_hz = (wreck_hz / 2).clamp(4, 16);

    let mut in_x: Vec<(usize, i32, i32)> = on_side
        .iter()
        .copied()
        .filter(|&(_, cx, _)| (cx - pref_x).abs() <= core_hx)
        .collect();

    let target_x = if !in_x.is_empty() {
        pref_x
    } else {
        let nearest = on_side
            .iter()
            .copied()
            .min_by_key(|&(_, cx, cz)| ((cx - pref_x).abs(), -(cz - center_z).abs()))
            .unwrap();
        in_x = on_side
            .iter()
            .copied()
            .filter(|&(_, cx, _)| (cx - nearest.1).abs() <= core_hx)
            .collect();
        nearest.1
    };

    let mut best_key = (0usize, 0u32, 0i32);
    let mut best_z = in_x[0].2;
    for &(_, _, cand_z) in &in_x {
        let mut hits = 0usize;
        let mut leg_mask = 0u64;
        for &(leg, _, cz) in &in_x {
            if (cz - cand_z).abs() <= core_hz {
                hits += 1;
                leg_mask |= 1u64 << (leg & 63);
            }
        }
        let key = (hits, leg_mask.count_ones(), (cand_z - center_z).abs());
        if key > best_key {
            best_key = key;
            best_z = cand_z;
        }
    }

    let mut z_sum = 0i64;
    let mut z_count = 0i64;
    for &(_, _, cz) in &in_x {
        if (cz - best_z).abs() <= core_hz {
            z_sum += i64::from(cz);
            z_count += 1;
        }
    }
    let target_z = ((z_sum + z_count / 2) / z_count) as i32;
    [target_x, target_z]
}

#[test]
fn spider_steps_onto_exploded_tank_and_building_stump_while_tank_collides_and_detours() {
    use crate::blast::{battle::Order, BlastRange};
    use modding::{
        explosion::ExplosionConfig,
        range::{RangeUnitDef, RangeUnitKind},
    };
    use nav::vehicle::support::STRUCTURE_KIND;

    let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let probe_feet = probe_spider_walk_ready_feet(
        c,
        [1024, 256, 1024],
        [512, 512],
        [220, 32, 560],
        [660, 560],
        560,
    );
    let tank_half = Obstacle::of_unit(&super::super::RangeUnit::of_kind(
        RangeUnitKind::Tank,
        [410, 32, 490],
    ))
    .half;
    let stump_half = Obstacle::of_unit(&super::super::RangeUnit::of_kind(
        RangeUnitKind::PowerPlantT2,
        [430, 32, 635],
    ))
    .half;
    let tank_at = pick_wreck_center_on_ankle_track(
        &probe_feet,
        560,
        -1,
        410,
        tank_half[0].to_int_trunc(),
        tank_half[1].to_int_trunc(),
    );
    let stump_at = pick_wreck_center_on_ankle_track(
        &probe_feet,
        560,
        1,
        430,
        stump_half[0].to_int_trunc(),
        stump_half[1].to_int_trunc(),
    );

    let l = make_flat_range_layout(
        [1024, 256, 1024],
        [512, 512],
        vec![
            // 0: Spider walking along +X at z = 560.
            RangeUnitDef { kind: RangeUnitKind::Spider, at: [220, 32, 560], allied: true, weapon: None },
            // 1: Exploded Tank hull centered under Spider's real left ankle track.
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [tank_at[0].try_into().unwrap(), 32, tank_at[1].try_into().unwrap()],
                allied: false,
                weapon: None,
            },
            // 2: Exploded PowerPlantT2 building stump centered under Spider's real right ankle track.
            RangeUnitDef {
                kind: RangeUnitKind::PowerPlantT2,
                at: [stump_at[0].try_into().unwrap(), 32, stump_at[1].try_into().unwrap()],
                allied: false,
                weapon: None,
            },
            // 3: Live Tank driving along +X at z = 240 toward an exploded Tank hull.
            RangeUnitDef { kind: RangeUnitKind::Tank, at: [220, 32, 240], allied: true, weapon: None },
            // 4: Exploded Tank hull directly blocking the live Tank's lane.
            RangeUnitDef { kind: RangeUnitKind::Tank, at: [400, 32, 240], allied: false, weapon: None },
            // 5: Vaporized wreck (0 remaining solid voxels) directly on live Tank's goal - must NOT ghost-block.
            RangeUnitDef { kind: RangeUnitKind::Tank, at: [580, 32, 240], allied: false, weapon: None },
        ],
    );
    let mut r = BlastRange::with_layout(c, l).unwrap();
    r.set_physics_workers(1);
    r.set_navigation_workers(1);
    r.start_free_control().unwrap();

    destroy_unit_above(&mut r, 1, Some(18));
    destroy_unit_above(&mut r, 2, Some(12));
    destroy_unit_above(&mut r, 4, None);
    destroy_unit_above(&mut r, 5, Some(0));
    assert!(r.matter.economy.ledger.balanced());

    let obs_vaporized = Obstacle::of_unit(&r.units[5]);
    assert_eq!(obs_vaporized.half, [Fx::ZERO; 2], "0-voxel wreck must not leave a ghost collider");
    assert!(!Obstacle::of_unit(&r.units[3]).overlaps_obstacle(&obs_vaporized));

    let obs_spider = Obstacle::of_unit(&r.units[0]);
    let obs_wreck_tank = Obstacle::of_unit(&r.units[1]);
    let obs_wreck_stump = Obstacle::of_unit(&r.units[2]);
    assert!(obs_wreck_tank.wreck && obs_wreck_stump.wreck);
    assert!(
        !obs_spider.overlaps_obstacle(&obs_wreck_tank)
            && !obs_spider.overlaps_obstacle(&obs_wreck_stump),
        "Spider with 5.0m clearance must straddle low exploded hulls without hull-routing refusal"
    );
    assert!(
        Obstacle::of_unit(&r.units[3]).overlaps_obstacle(&Obstacle::of_unit(&r.units[4])),
        "Tracked Tank must physically collide with exploded Tank hull"
    );

    assert!(r.battle_order(0, Order::Move, Some([660, 560])));
    assert!(r.battle_order(3, Order::Move, Some([580, 240])));

    const ID_MASK: u64 = (1u64 << 60) - 1;
    let mut tank_section_ids = std::collections::BTreeSet::new();
    let mut stump_section_ids = std::collections::BTreeSet::new();
    let record_wreck_sections =
        |r: &BlastRange,
         tank_ids: &mut std::collections::BTreeSet<u64>,
         stump_ids: &mut std::collections::BTreeSet<u64>| {
            for f in &r.matter.debris.fragments {
                if let Some(chunk) = f.chunk.as_deref() {
                    match chunk.template {
                        1 => {
                            tank_ids.insert(f.id & ID_MASK);
                        }
                        2 => {
                            stump_ids.insert(f.id & ID_MASK);
                        }
                        _ => {}
                    }
                }
            }
        };
    record_wreck_sections(&r, &mut tank_section_ids, &mut stump_section_ids);

    let mut spider_ready_on_tank = false;
    let mut spider_ready_on_stump = false;
    let mut max_tank_foot_y = Fx::ZERO;
    let mut max_stump_foot_y = Fx::ZERO;
    let mut tank_max_detour = Fx::ZERO;
    let mut restored_copy: Option<BlastRange> = None;

    for tick in 0..400 {
        r.step();
        record_wreck_sections(&r, &mut tank_section_ids, &mut stump_section_ids);
        if let Some(copy) = &mut restored_copy {
            copy.step();
            assert_eq!(
                r.state_hash(),
                copy.state_hash(),
                "snapshot/restore state_hash diverged at tick {tick}"
            );
        }
        assert!(
            r.rubble.get(&tank_at).is_none() && r.rubble.get(&stump_at).is_none(),
            "Variant B must not dump wreck hulls into Rubble.0 terrain floor"
        );
        assert!(!r.rubble.structures().is_empty(), "Rubble.5 structures must index exploded hulls");

        let tank_obs = Obstacle::of_unit(&r.units[3]);
        let dead_tank_obs = Obstacle::of_unit(&r.units[4]);
        assert!(
            tank_obs.penetration(&dead_tank_obs) <= HULL_CONTACT_SLOP,
            "live Tank penetrated dead Tank hull at tick {tick}: {:?}",
            tank_obs.penetration(&dead_tank_obs)
        );
        tank_max_detour = tank_max_detour.max(r.units[3].motion.pos[2].sub(Fx::from_int(240)).abs());

        for (leg, foot) in r.units[0].motion.feet.iter().enumerate() {
            let Some(contact) = foot.contact else { continue };
            let cx = contact.pos.x.to_int_trunc();
            let cz = contact.pos.z.to_int_trunc();
            let mut col_top = 32i32;
            r.rubble.structures().for_each_at(cx, cz, |st| {
                if !st.moving {
                    if let Some([_, top_y]) = st.column_at(cx, cz) {
                        col_top = col_top.max(i32::from(top_y));
                    }
                }
            });
            if foot.planted() && col_top > 38 {
                assert!(
                    contact.pos.y >= Fx::from_int(col_top - 3),
                    "Spider leg {leg} clipped through wreck column ({cx},{cz}) top={col_top} at y={:?} tick={tick}",
                    contact.pos.y
                );
            }
            if foot.ready() && foot.support.source.is_some_and(|s| s.kind == STRUCTURE_KIND) {
                let raw_id = foot.support.source.unwrap().id;
                let tag = raw_id >> 60;
                let sid = raw_id & ID_MASK;
                if (tag == 0 && sid == 1) || (tag == 1 && tank_section_ids.contains(&sid)) {
                    max_tank_foot_y = max_tank_foot_y.max(contact.pos.y);
                    if contact.pos.y >= Fx::from_int(44) {
                        spider_ready_on_tank = true;
                    }
                }
                if (tag == 0 && sid == 2) || (tag == 1 && stump_section_ids.contains(&sid)) {
                    max_stump_foot_y = max_stump_foot_y.max(contact.pos.y);
                    if contact.pos.y >= Fx::from_int(40) {
                        spider_ready_on_stump = true;
                    }
                }
            }
        }
        if restored_copy.is_none() && (spider_ready_on_tank || spider_ready_on_stump) {
            let snap = r.snapshot();
            let mut copy = BlastRange::restore(r.config, &snap).expect("restore structure-supported spider");
            copy.set_physics_workers(2);
            copy.set_navigation_workers(2);
            assert_eq!(r.state_hash(), copy.state_hash());
            restored_copy = Some(copy);
        }
    }

    assert!(
        r.units[0].motion.pos[0] > Fx::from_int(620),
        "Spider failed to walk across exploded hulls: pos={:?} tank_at={tank_at:?} tank_h={:?} (mm={}) stump_at={stump_at:?} stump_h={:?} (mm={}) on_tank={} (max_y={:?}) on_stump={} (max_y={:?})",
        r.units[0].motion.pos,
        obs_wreck_tank.height,
        r.units[1].body.mm,
        obs_wreck_stump.height,
        r.units[2].body.mm,
        spider_ready_on_tank,
        max_tank_foot_y,
        spider_ready_on_stump,
        max_stump_foot_y
    );
    assert!(
        spider_ready_on_tank,
        "Spider never planted a Ready sole onto the exploded Tank hull: tank_at={tank_at:?} tank_half={:?} tank_h={:?} (mm={}) max_y={:?}",
        obs_wreck_tank.half,
        obs_wreck_tank.height,
        r.units[1].body.mm,
        max_tank_foot_y
    );
    assert!(
        spider_ready_on_stump,
        "Spider never planted a Ready sole onto the exploded building stump: stump_at={stump_at:?} stump_h={:?} (mm={}) max_y={:?}",
        obs_wreck_stump.height,
        r.units[2].body.mm,
        max_stump_foot_y
    );
    assert!(
        tank_max_detour > Fx::from_int(18) && r.units[3].motion.pos[0] > Fx::from_int(540),
        "live Tank did not detour around dead Tank to reach goal: detour={tank_max_detour:?} pos={:?}",
        r.units[3].motion.pos
    );
    let copy = restored_copy.expect("checkpoint while standing on structure must trigger");
    assert_eq!(r.snapshot(), copy.snapshot());
    assert!(r.matter.economy.ledger.balanced());
}

#[test]
fn spider_classic_and_foundry_footprints_and_clearance_caps() {
    use modding::range::RangeUnitKind;

    let make = |half: [i32; 2], height: i32, clearance: i32, wreck: bool| Obstacle {
        pos: [Fx::from_int(400), Fx::from_int(32), Fx::from_int(400)],
        height: Fx::from_int(height),
        clearance: Fx::from_int(clearance),
        wreck,
        half: [Fx::from_int(half[0]), Fx::from_int(half[1])],
        ..Obstacle::default()
    };

    let normal = make([32, 20], 32, 0, false);
    let giant = make([160, 160], 320, 90, false);
    let classic_live = make([88, 80], 100, 50, false);
    let classic_wreck = make([88, 80], 40, 50, true);
    let foundry_live = make([88, 84], 104, 32, false);
    let foundry_wreck = make([88, 84], 34, 32, true);
    let effective_spider = make([56, 56], 104, 32, false);
    let eff_norm = [Fx::from_int(56), Fx::from_int(56)];
    let eff_giant = [Fx::from_int(42), Fx::from_int(42)];

    for sp in [classic_live, classic_wreck, foundry_live, foundry_wreck] {
        assert_eq!(sp.effective_half(&normal), eff_norm);
        assert_eq!(sp.effective_half(&giant), eff_giant);
    }

    let unrelated_square = make([56, 56], 100, 0, false);
    let unrelated_rect = make([88, 82], 104, 0, false);
    let unrelated_short = make([88, 84], 70, 0, false);
    assert_eq!(unrelated_square.effective_half(&giant), [Fx::from_int(56), Fx::from_int(56)]);
    assert_eq!(unrelated_rect.effective_half(&normal), [Fx::from_int(88), Fx::from_int(82)]);
    assert_eq!(unrelated_short.effective_half(&normal), [Fx::from_int(88), Fx::from_int(84)]);

    let tank_wreck_32 = make([32, 20], 32, 0, true);
    let over_clearance_33 = make([32, 20], 33, 0, true);
    let wide_stump_24 = make([64, 64], 24, 0, true);
    let wide_stump_29 = make([64, 64], 29, 0, true);
    for sp in [foundry_live, effective_spider] {
        assert!(!sp.overlaps_obstacle(&tank_wreck_32));
        assert!(sp.overlaps_obstacle(&over_clearance_33));
        assert!(!sp.overlaps_obstacle(&wide_stump_24));
        assert!(sp.overlaps_obstacle(&wide_stump_29));
    }

    let live_u = super::super::RangeUnit::of_kind(RangeUnitKind::Spider, [200, 32, 200]);
    let obs = Obstacle::of_unit(&live_u);
    let (full, eff, height, head) = live_u.motion.obstacle_footprint(&live_u.body);
    assert_eq!(full, obs.half);
    assert_eq!(eff, eff_norm);
    assert_eq!(eff, obs.effective_half(&normal));
    assert_eq!(height, obs.height);
    assert_eq!(head, obs.head);
}

#[test]
fn exploded_tall_building_detached_huge_chunk_and_body_slab_enforce_variant_b() {
    use crate::blast::{battle::Order, BlastRange};
    use crate::gait::{Readiness, SupportReason};
    use modding::{
        explosion::ExplosionConfig,
        range::{RangeLayout, RangeUnitDef, RangeUnitKind},
    };
    use nav::vehicle::support::{Structure, Structures, SupportRef, STRUCTURE_KIND};

    let mut l = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    l.size = [1024, 256, 1024];
    l.ground_level = 32;
    l.clear_min = [0, 0];
    l.clear_max = [1024, 1024];
    l.blocks.clear();
    l.shields.clear();
    l.mounds.clear();
    l.roads.clear();
    l.course = None;
    l.economy = None;
    l.ready = None;
    l.gun = [48, 100, 48];
    l.target = [512, 31, 512];
    l.battle = true;
    l.endless_battle = true;
    l.units = vec![
        // 0: Spider ordered across a tall exploded PowerPlantT1 (height ~ 88 > clearance 50) -> must detour!
        RangeUnitDef { kind: RangeUnitKind::Spider, at: [220, 32, 800], allied: true, weapon: None },
        // 1: Tall exploded PowerPlantT1 (core destroyed, tall ring still standing).
        RangeUnitDef { kind: RangeUnitKind::PowerPlantT1, at: [420, 32, 800], allied: false, weapon: None },
        // 2: Spider walking across a huge detached building/unit Chunk fragment (`f.chunk.is_some()`).
        RangeUnitDef { kind: RangeUnitKind::Spider, at: [220, 32, 480], allied: true, weapon: None },
        // 3: Live Tank driving toward a second huge detached Chunk fragment -> must collide & detour!
        RangeUnitDef { kind: RangeUnitKind::Tank, at: [220, 32, 200], allied: true, weapon: None },
    ];
    let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let mut r = BlastRange::with_layout(c, l).unwrap();
    r.set_physics_workers(1);
    r.set_navigation_workers(1);
    r.start_free_control().unwrap();

    // Destroy core of PowerPlantT1 without cutting its tall reactor ring (height ~ 88 > Spider clearance 50).
    destroy_unit_above(&mut r, 1, None);
    assert!(
        Obstacle::of_unit(&r.units[0]).overlaps_obstacle(&Obstacle::of_unit(&r.units[1])),
        "Tall ruined building (height > Spider clearance) must still block Spider hull"
    );

    // Emit two genuine resting large `Chunk` fragments (`32 x 16 x 32` = 16,384 cells, 1.6m tall):
    // one under Spider#2's left leg track (`[410, 32, 410]`), one blocking Tank#3 (`[390, 32, 200]`).
    for (frag_idx, [fx, fz]) in [[410i32, 410], [390, 200]].into_iter().enumerate() {
        let mut cells = Vec::with_capacity(32 * 16 * 32);
        for z in 0..32u8 {
            for y in 0..16u8 {
                for x in 0..32u8 {
                    cells.push([x, y, z]);
                }
            }
        }
        let count = cells.len() as u32;
        let held = r.matter.economy.ledger.create(crate::matter::Kind::Debris, 0, u64::MAX);
        let amount = u64::from(count) * r.matter.economy.per_voxel(3);
        r.matter.economy.ledger.reveal(r.matter.economy.ground, amount);
        r.matter.economy.ledger.transfer(r.matter.economy.ground, held, amount);
        let frame = crate::damage::Frame {
            base: V3::new(Fx::from_int(fx - 16), Fx::from_int(32), Fx::from_int(fz - 16)),
            x: V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO),
            y: V3::UP,
            z: V3::new(Fx::ZERO, Fx::ZERO, Fx::ONE),
            scale: Fx::ONE,
            centre: [Fx::ZERO; 3],
        };
        let mut frag = crate::burst::Fragment {
            id: 900 + frag_idx as u64,
            position: V3::ZERO,
            velocity: V3::ZERO,
            material: 3,
            paint: Some([1, 0, 0]),
            mm: 100,
            basis: [
                V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO),
                V3::UP,
                V3::new(Fx::ZERO, Fx::ZERO, Fx::ONE),
            ],
            mass_g: u64::from(count) * 1000,
            count,
            shape: 1,
            side: 2,
            chunk: None,
            held,
            resting: true,
        };
        crate::burst::body_fragments::set_geometry(&mut frag, 0, None, frame, cells, 0, true);
        assert!(frag.chunk.is_some());
        r.matter.debris.fragments.push(frag);
    }
    let mut large_obs = Vec::new();
    r.append_large_debris_obstacles(&mut large_obs);
    assert_eq!(large_obs.len(), 2, "both resting huge Chunk fragments must emit wreck Obstacles");

    assert!(r.battle_order(0, Order::Move, Some([640, 800])));
    assert!(r.battle_order(2, Order::Move, Some([640, 480])));
    assert!(r.battle_order(3, Order::Move, Some([580, 200])));

    let mut spider0_detour = Fx::ZERO;
    let mut spider2_on_chunk = false;
    let mut tank3_detour = Fx::ZERO;

    // Larger 3D PowerPlantT1 requires a ~129-unit lateral detour (~500 world-unit arc).
    for tick in 0..540 {
        r.step();
        let sp0_obs = Obstacle::of_unit(&r.units[0]);
        let bld_obs = Obstacle::of_unit(&r.units[1]);
        assert!(
            sp0_obs.penetration(&bld_obs) <= HULL_CONTACT_SLOP,
            "Spider penetrated tall ruined building at tick {tick}"
        );
        spider0_detour = spider0_detour.max(r.units[0].motion.pos[2].sub(Fx::from_int(800)).abs());

        let mut chunk_obs = Vec::new();
        r.append_large_debris_obstacles(&mut chunk_obs);
        let tk3_obs = Obstacle::of_unit(&r.units[3]);
        for co in &chunk_obs {
            assert!(
                tk3_obs.penetration(co) <= HULL_CONTACT_SLOP,
                "Tank penetrated huge detached Chunk at tick {tick}: {:?}",
                tk3_obs.penetration(co)
            );
        }
        tank3_detour = tank3_detour.max(r.units[3].motion.pos[2].sub(Fx::from_int(200)).abs());

        for foot in &r.units[2].motion.feet {
            if foot.ready()
                && foot
                    .support
                    .source
                    .is_some_and(|s| s.kind == STRUCTURE_KIND && (s.id >> 60) == 1)
                && foot.contact.unwrap().pos.y >= Fx::from_int(44)
            {
                spider2_on_chunk = true;
            }
        }
    }

    let bld_obs = Obstacle::of_unit(&r.units[1]);
    assert!(
        spider0_detour > Fx::from_int(30) && r.units[0].motion.pos[0] > Fx::from_int(580),
        "Spider must detour around tall ruined PowerPlantT1 and reach goal: detour={spider0_detour:?} pos={:?} bld_h={:?} bld_half={:?}",
        r.units[0].motion.pos,
        bld_obs.height,
        bld_obs.half
    );
    assert!(
        spider2_on_chunk && r.units[2].motion.pos[0] > Fx::from_int(600),
        "Spider must step onto huge detached Chunk fragment (`tag=1`): on_chunk={spider2_on_chunk} pos={:?}",
        r.units[2].motion.pos
    );
    assert!(
        tank3_detour > Fx::from_int(16) && r.units[3].motion.pos[0] > Fx::from_int(520),
        "Tank must detour around huge detached Chunk fragment: detour={tank3_detour:?} pos={:?}",
        r.units[3].motion.pos
    );

    // Verify collapsed unbaked `voxel::bodies::Body` slab (`tag=2`) obstacle + foot support + wake/remove lifecycle.
    let mut slab_world = World::new(512, 256, 512, 65536, Box::new(Ground(Arc::new(AtomicUsize::new(0)))));
    let mut slab_cells = Vec::with_capacity(32 * 16 * 32);
    for z in 170..202u32 {
        for y in 16..32u32 {
            for x in 200..232u32 {
                slab_world.queue_edit(voxel::Edit::put(x, y, z, 3));
                slab_cells.push((x, y, z));
            }
        }
    }
    slab_world.flush();
    let mut slab = voxel::bodies::Body::from_world_cells(&slab_world, &slab_cells).unwrap();
    slab.id = 77;
    slab.resting = true;
    slab.fresh = false;
    slab.vy = Fx::ZERO;
    let mut slab_obs = Vec::new();
    BlastRange::push_large_debris_obstacles(&[], std::slice::from_ref(&slab), &mut slab_obs);
    assert_eq!(slab_obs.len(), 1);
    assert!(slab_obs[0].wreck && slab_obs[0].height == Fx::from_int(16));

    let world = World::new(512, 256, 512, 65536, Box::new(Ground(Arc::new(AtomicUsize::new(0)))));
    let spider_body = voxel::unit::spider();
    let (content, pose) = slab.support_fingerprints();
    let mut spans = Vec::new();
    slab.visit_world_columns(|wx, wz, y0, y1| spans.push((wx, wz, y0, y1)));
    let st_rest = Structure::from_spans(
        SupportRef { kind: STRUCTURE_KIND, id: (2u64 << 60) | 77, content, pose },
        true,
        false,
        &spans,
    )
    .unwrap();
    let rubble_rest = nav::vehicle::Rubble::new().with_structures(Structures::from_sorted(vec![st_rest]));
    let quiet = nav::vehicle::Changed::default();
    let mut sm = Motion::new([256, 16, 256], RangeUnitKind::Spider, &spider_body);
    sm.enabled = true;
    for tick in 0..10 {
        sm.step(&world, &spider_body, true, true, crate::mobility::Mobility::intact(true), &[], tick, 98, &rubble_rest, &quiet);
    }
    let slab_leg = sm
        .feet
        .iter()
        .position(|f| {
            f.ready()
                && f.support
                    .source
                    .is_some_and(|s| s.kind == STRUCTURE_KIND && (s.id >> 60) == 2)
                && f.contact.unwrap().pos.y >= Fx::from_int(30)
        })
        .expect("Spider must plant Ready foot on resting Body slab at y=32");

    // Waking the Body slab (`moving = true`) must reject weight (`SupportReason::Moving`) without shifting ankle.
    let before_contact = sm.feet[slab_leg].contact;
    let st_moving = Structure::from_spans(
        SupportRef { kind: STRUCTURE_KIND, id: (2u64 << 60) | 77, content, pose: pose ^ 1 },
        false,
        true,
        &spans,
    )
    .unwrap();
    let mut rubble_moving = nav::vehicle::Rubble::new().with_structures(Structures::from_sorted(vec![st_moving]));
    let mut ch = quiet.clone();
    rubble_rest.structures().changes(rubble_moving.structures(), &mut ch);
    rubble_moving.set_support_changes(ch.clone());
    sm.invalidate_ground(Some(&ch));
    sm.refresh_footing(&world, &rubble_moving, &spider_body, Some(&ch));
    assert_eq!(sm.feet[slab_leg].contact, before_contact);
    assert_eq!(sm.feet[slab_leg].support.readiness, Readiness::Rejected);
    assert_eq!(sm.feet[slab_leg].support.reason, SupportReason::Moving);
}

#[test]
fn opus_review_wreck_footprints_climb_limits_plateau_and_dent_stability() {
    use crate::blast::{battle::Order, BlastRange};
    use modding::{
        explosion::ExplosionConfig,
        range::{RangeLayout, RangeUnitDef, RangeUnitKind},
    };
    use nav::vehicle::support::{Structure, Structures, SupportRef, STRUCTURE_KIND};

    // 1. C1 + H2: Destroyed walkers & buildings retain exact navigation footprints (neither 3x canvas inflation nor 55% ruin shrink).
    let live_tank = Obstacle::of_unit(&super::super::RangeUnit::of_kind(RangeUnitKind::Tank, [200, 32, 200]));
    let live_spider = Obstacle::of_unit(&super::super::RangeUnit::of_kind(RangeUnitKind::Spider, [200, 32, 200]));
    for kind in [
        RangeUnitKind::Walker04,
        RangeUnitKind::Strider,
        RangeUnitKind::Spider,
        RangeUnitKind::TurretT1,
        RangeUnitKind::PowerPlantT2,
    ] {
        let mut u = super::super::RangeUnit::of_kind(kind, [400, 32, 400]);
        let alive_vs_tank = Obstacle::of_unit(&u).effective_half(&live_tank);
        let alive_vs_spider = Obstacle::of_unit(&u).effective_half(&live_spider);
        u.status.alive = false;
        let ny = usize::from(u.body.vol.ny);
        for z in 0..usize::from(u.body.vol.nz) {
            for y in (ny / 3)..ny {
                for x in 0..usize::from(u.body.vol.nx) {
                    u.body.remove(x, y, z);
                }
            }
        }
        let dead_obs = Obstacle::of_unit(&u);
        assert_eq!(
            dead_obs.effective_half(&live_tank),
            alive_vs_tank,
            "{kind:?} dead wreck changed effective_half vs Tank"
        );
        assert_eq!(
            dead_obs.effective_half(&live_spider),
            alive_vs_spider,
            "{kind:?} dead wreck changed/shrank effective_half vs Spider"
        );
    }

    // 2. H1: Climb/straddle compatibility across walker morphologies + wide sub-belly ruin blocks Spider.
    let mut dead_tank = super::super::RangeUnit::of_kind(RangeUnitKind::Tank, [400, 32, 400]);
    dead_tank.status.alive = false;
    let dead_tank_obs = Obstacle::of_unit(&dead_tank);
    let walker04_obs = Obstacle::of_unit(&super::super::RangeUnit::of_kind(RangeUnitKind::Walker04, [400, 32, 400]));
    let commander_obs = Obstacle::of_unit(&super::super::RangeUnit::of_kind(RangeUnitKind::Commander, [400, 32, 400]));
    assert!(!live_spider.overlaps_obstacle(&dead_tank_obs), "Spider straddles narrow Tank wreck");
    assert!(walker04_obs.overlaps_obstacle(&dead_tank_obs), "Walker04 (step=8, narrow biped tunnel) must detour Tank wreck");
    assert!(commander_obs.overlaps_obstacle(&dead_tank_obs), "Commander must detour Tank wreck");

    let mut wide_sub_belly_ruin = super::super::RangeUnit::of_kind(RangeUnitKind::PowerPlantT3, [400, 32, 400]);
    wide_sub_belly_ruin.status.alive = false;
    let ruin_cut_y = body_cut_y_for_world_height(wide_sub_belly_ruin.body.mm, 38);
    for z in 0..usize::from(wide_sub_belly_ruin.body.vol.nz) {
        for y in ruin_cut_y..usize::from(wide_sub_belly_ruin.body.vol.ny) {
            for x in 0..usize::from(wide_sub_belly_ruin.body.vol.nx) {
                wide_sub_belly_ruin.body.remove(x, y, z);
            }
        }
    }
    for (seg, gone) in wide_sub_belly_ruin
        .body
        .segments
        .iter_mut()
        .zip(wide_sub_belly_ruin.seg_gone.iter_mut())
    {
        if *gone {
            continue;
        }
        for z in 0..usize::from(seg.body.vol.nz) {
            for y in 0..usize::from(seg.body.vol.ny) {
                for x in 0..usize::from(seg.body.vol.nx) {
                    seg.body.remove(x, y, z);
                }
            }
        }
        *gone = true;
    }
    wide_sub_belly_ruin.revision = wide_sub_belly_ruin.revision.wrapping_add(1);
    let ruin38_obs = Obstacle::of_unit(&wide_sub_belly_ruin);
    assert!(
        ruin38_obs.height > Fx::from_int(28) && ruin38_obs.height <= Fx::from_int(50),
        "fixture height={:?} (mm={} cut_y={} ny={} half={:?})",
        ruin38_obs.height,
        wide_sub_belly_ruin.body.mm,
        ruin_cut_y,
        wide_sub_belly_ruin.body.vol.ny,
        ruin38_obs.half
    );
    assert!(
        live_spider.overlaps_obstacle(&ruin38_obs),
        "Wide 3.8m ruin (unclimbable >2.8m and unstraddleable width) must block Spider so it detours: spider_clear={:?} ruin_h={:?} ruin_half={:?} ruin_eff_half={:?}",
        live_spider.clearance,
        ruin38_obs.height,
        ruin38_obs.half,
        ruin38_obs.effective_half(&live_spider)
    );

    // 3. M6 + H3(b): 0.9m-tall (9-unit) resting Chunk emits Obstacle above tracked step_height (5),
    // and cosmetic dents on a dead wreck do not alter geometry_fingerprint or invalidate Ready feet.
    let mut l = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
    l.size = [768, 256, 768];
    l.ground_level = 32;
    l.clear_min = [0, 0];
    l.clear_max = [768, 768];
    l.blocks.clear();
    l.shields.clear();
    l.mounds.clear();
    l.roads.clear();
    l.course = None;
    l.economy = None;
    l.ready = None;
    l.gun = [48, 100, 48];
    l.target = [384, 31, 384];
    l.battle = true;
    l.endless_battle = true;
    let c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let probe_feet = probe_spider_walk_ready_feet(
        c,
        [768, 256, 768],
        [384, 384],
        [180, 32, 384],
        [560, 384],
        520,
    );
    let stump_half = Obstacle::of_unit(&super::super::RangeUnit::of_kind(
        RangeUnitKind::PowerPlantT2,
        [430, 32, 454],
    ))
    .half;
    let stump_at = pick_wreck_center_on_ankle_track(
        &probe_feet,
        384,
        1,
        430,
        stump_half[0].to_int_trunc(),
        stump_half[1].to_int_trunc(),
    );
    l.units = vec![
        RangeUnitDef { kind: RangeUnitKind::Spider, at: [180, 32, 384], allied: true, weapon: None },
        RangeUnitDef {
            kind: RangeUnitKind::PowerPlantT2,
            at: [stump_at[0].try_into().unwrap(), 32, stump_at[1].try_into().unwrap()],
            allied: false,
            weapon: None,
        },
        RangeUnitDef { kind: RangeUnitKind::Tank, at: [180, 32, 180], allied: true, weapon: None },
    ];
    let mut r = BlastRange::with_layout(c, l).unwrap();
    r.set_physics_workers(1);
    r.set_navigation_workers(1);
    r.start_free_control().unwrap();
    destroy_unit_above(&mut r, 1, Some(12));

    let mut low_chunk_cells = Vec::new();
    for z in 0..16u8 {
        for y in 0..9u8 {
            for x in 0..16u8 {
                low_chunk_cells.push([x, y, z]);
            }
        }
    }
    let count = low_chunk_cells.len() as u32;
    let held = r.matter.economy.ledger.create(crate::matter::Kind::Debris, 0, u64::MAX);
    let amount = u64::from(count) * r.matter.economy.per_voxel(3);
    r.matter.economy.ledger.reveal(r.matter.economy.ground, amount);
    r.matter.economy.ledger.transfer(r.matter.economy.ground, held, amount);
    let frame = crate::damage::Frame {
        base: V3::new(Fx::from_int(340), Fx::from_int(32), Fx::from_int(172)),
        x: V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO),
        y: V3::UP,
        z: V3::new(Fx::ZERO, Fx::ZERO, Fx::ONE),
        scale: Fx::ONE,
        centre: [Fx::ZERO; 3],
    };
    let mut frag9 = crate::burst::Fragment {
        id: 950,
        position: V3::ZERO,
        velocity: V3::ZERO,
        material: 3,
        paint: Some([1, 0, 0]),
        mm: 100,
        basis: [V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO), V3::UP, V3::new(Fx::ZERO, Fx::ZERO, Fx::ONE)],
        mass_g: u64::from(count) * 1000,
        count,
        shape: 1,
        side: 2,
        chunk: None,
        held,
        resting: true,
    };
    crate::burst::body_fragments::set_geometry(&mut frag9, 0, None, frame, low_chunk_cells, 0, true);
    r.matter.debris.fragments.push(frag9);
    let mut low_obs = Vec::new();
    r.append_large_debris_obstacles(&mut low_obs);
    assert_eq!(low_obs.len(), 1, "9-unit (0.9m > 0.5m tank step) Chunk must emit wreck Obstacle");
    assert!(r.battle_order(0, Order::Move, Some([560, 384])));
    assert!(r.battle_order(2, Order::Move, Some([480, 180])));

    let mut on_stump_leg = None;
    let mut tank_detour = Fx::ZERO;
    for _ in 0..240 {
        r.step();
        tank_detour = tank_detour.max(r.units[2].motion.pos[2].sub(Fx::from_int(180)).abs());
        if on_stump_leg.is_none() {
            on_stump_leg = r.units[0].motion.feet.iter().position(|f| {
                f.ready()
                    && f.planted()
                    && f.support.source.is_some_and(|s| s.kind == STRUCTURE_KIND)
            });
            if let Some(leg_idx) = on_stump_leg {
                let fp_before = r.units[1].geometry_fingerprint();
                let src_before = r.units[0].motion.feet[leg_idx].support.source;
                r.units[1].dents.insert([10, 2, 10], 500);
                r.units[1].revision += 1;
                assert_eq!(
                    r.units[1].geometry_fingerprint(),
                    fp_before,
                    "cosmetic dent must not churn geometry_fingerprint"
                );
                r.step();
                assert_eq!(
                    r.units[0].motion.feet[leg_idx].support.source,
                    src_before,
                    "cosmetic dent must not trigger SourceChanged/Removed on planted foot"
                );
            }
        }
    }
    assert!(on_stump_leg.is_some(), "Spider must plant a Ready foot on PowerPlantT2 stump");
    assert!(
        tank_detour > Fx::from_int(12) && r.units[2].motion.pos[0] > Fx::from_int(440),
        "Tank must detour around 0.9m-tall (9-unit) Chunk: detour={tank_detour:?} pos={:?}",
        r.units[2].motion.pos
    );

    // 4. M8: Spider climbing completely onto a wide 22-unit-tall (2.2m) Structure plateau keeps all 8 feet Ready and raises chassis.
    let world = World::new(768, 256, 768, 65536, Box::new(Ground(Arc::new(AtomicUsize::new(0)))));
    let spider_body = voxel::unit::spider();
    let mut plateau_spans = Vec::new();
    for wz in 260..520 {
        for wx in 340..620 {
            plateau_spans.push((wx, wz, 16u16, 38u16)); // +22 units above y=16 ground
        }
    }
    let st_plateau = Structure::from_spans(
        SupportRef { kind: STRUCTURE_KIND, id: (2u64 << 60) | 301, content: 0x1234, pose: 0x5678 },
        true,
        false,
        &plateau_spans,
    )
    .unwrap();
    let rubble_plateau = nav::vehicle::Rubble::new().with_structures(Structures::from_sorted(vec![st_plateau]));
    let quiet = nav::vehicle::Changed::default();
    let mut m_plat = Motion::new([220, 16, 390], RangeUnitKind::Spider, &spider_body);
    m_plat.enabled = true;
    assert!(m_plat.move_to(&world, [480, 390], &spider_body, &[], &rubble_plateau));
    for tick in 0..340 {
        m_plat.allow_start(true);
        m_plat.step(&world, &spider_body, true, true, crate::mobility::Mobility::intact(true), &[], tick, 98, &rubble_plateau, &quiet);
        if m_plat.destination.is_none() {
            for s in 1..=20 {
                m_plat.step(&world, &spider_body, true, true, crate::mobility::Mobility::intact(true), &[], tick + s, 98, &rubble_plateau, &quiet);
            }
            break;
        }
    }
    assert!(
        m_plat.pos[0] > Fx::from_int(450) && m_plat.pos[1] >= Fx::from_int(35),
        "Spider must climb onto 22-unit plateau and raise its hull: pos={:?}",
        m_plat.pos
    );
    let ready_on_plateau = m_plat
        .feet
        .iter()
        .filter(|f| {
            f.ready()
                && f.support.source.is_some_and(|s| s.kind == STRUCTURE_KIND)
                && f.contact.unwrap().pos.y >= Fx::from_int(37)
        })
        .count();
    assert!(
        ready_on_plateau >= 6,
        "Spider standing on wide 22-unit plateau must keep Ready feet on the plateau (`>=6/8`), got {ready_on_plateau}"
    );
}
