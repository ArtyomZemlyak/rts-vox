//! Persistent background authoritative `20 Hz` simulation worker (`SimWorker`)
//! and main-thread client coordinator (`SimWorkerClient`).
//!
//! Owns [`CommandRuntime`] on a dedicated OS thread, executes bounded command
//! batches at canonical tick boundaries, exports [`PublishedSimFrame`] off the
//! main thread, and recycles frame buffers back from `Main` in `O(1)`.

use super::{profile, BlastRange, ExplosionConfig, RangeLayout, Scene};
use bevy::prelude::Resource;
use sim_core::blast::{
    battle::commands::{
        runtime::{CommandId, CommandRuntime, Envelope, Limits, ResetError},
        Command,
    },
    placement::Validator,
    published_frame::PublishedSimFrame,
};
use std::{
    collections::VecDeque,
    sync::{
        mpsc::{self, Receiver, SyncSender, TryRecvError},
        Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const RUNTIME_LIMITS: Limits = Limits {
    retained: 8192,
    producers: 2,
    per_tick: 4096,
};

const FRAME_POOL_CAPACITY: usize = 4;

pub(crate) struct CompletedWorkerStep {
    pub epoch: u64,
    pub frame: Box<PublishedSimFrame>,
    pub step_duration: Duration,
    pub core_tick: Option<profile::CoreTick>,
}

enum WorkerReq {
    SubmitAndStep {
        epoch: u64,
        commands: Vec<Command>,
        trace: profile::StepTraceMode,
    },
    DrainPaused {
        epoch: u64,
        commands: Vec<Command>,
        reply: SyncSender<Option<Box<PublishedSimFrame>>>,
    },
    ConfigureWorkers {
        physics: Option<usize>,
        navigation: Option<usize>,
        reply: SyncSender<bool>,
    },
    ResetWorld {
        expected_epoch: u64,
        config: ExplosionConfig,
        layout: Option<RangeLayout>,
        reply: SyncSender<Result<(u64, Box<PublishedSimFrame>), String>>,
    },
    CheckoutExclusive {
        commands: Vec<Command>,
        reply: SyncSender<BlastRange>,
    },
    CheckinExclusive {
        sim_state: Box<BlastRange>,
        epoch: u64,
        reply: SyncSender<()>,
    },
    QueryStateHash {
        reply: SyncSender<u64>,
    },
    Shutdown,
}

enum WorkerSlot {
    Active {
        runtime: CommandRuntime,
        next_seq: u64,
        unacked: Vec<CommandId>,
    },
    Terminal {
        sim_state: Box<BlastRange>,
        epoch: u64,
    },
    CheckedOut {
        epoch: u64,
    },
}

impl WorkerSlot {
    fn from_range(mut sim_state: BlastRange, epoch: u64) -> Self {
        sim_state.set_replica_mode(false);
        sim_state.enable_client_outbox(false);
        match CommandRuntime::new(sim_state, epoch, RUNTIME_LIMITS) {
            Ok(runtime) => Self::Active {
                runtime,
                next_seq: 0,
                unacked: Vec::with_capacity(64),
            },
            Err(_) => {
                unreachable!("non-terminal world rejected by CommandRuntime::new")
            }
        }
    }

    fn from_range_any_phase(mut sim_state: BlastRange, epoch: u64) -> Self {
        sim_state.set_replica_mode(false);
        sim_state.enable_client_outbox(false);
        if sim_state.battle_mode()
            && !matches!(
                sim_state.battle.phase,
                sim_core::blast::battle::Phase::Setup | sim_core::blast::battle::Phase::Fighting
            )
        {
            Self::Terminal {
                sim_state: Box::new(sim_state),
                epoch,
            }
        } else {
            Self::from_range(sim_state, epoch)
        }
    }

    fn ack_completed(runtime: &mut CommandRuntime, unacked: &mut Vec<CommandId>) {
        unacked.retain(|&id| runtime.acknowledge(id).is_none());
    }

    fn submit_batch(
        runtime: &mut CommandRuntime,
        next_seq: &mut u64,
        unacked: &mut Vec<CommandId>,
        commands: Vec<Command>,
    ) {
        Self::ack_completed(runtime, unacked);
        let epoch = runtime.epoch();
        let requested_tick = runtime.world().tick;
        for command in commands {
            let seq = *next_seq;
            match runtime.submit(Envelope {
                epoch,
                producer: 0,
                sequence: seq,
                requested_tick,
                command,
            }) {
                Ok(receipt) => {
                    *next_seq = seq.saturating_add(1);
                    unacked.push(receipt.id);
                }
                Err(_) => break,
            }
        }
    }
}

fn acquire_frame(recycle_rx: &Receiver<Box<PublishedSimFrame>>) -> Box<PublishedSimFrame> {
    recycle_rx
        .try_recv()
        .unwrap_or_else(|_| Box::new(PublishedSimFrame::new()))
}

fn worker_loop(
    mut slot: WorkerSlot,
    req_rx: Receiver<WorkerReq>,
    step_tx: SyncSender<CompletedWorkerStep>,
    recycle_rx: Receiver<Box<PublishedSimFrame>>,
) {
    let validator = Validator::default();
    while let Ok(req) = req_rx.recv() {
        match req {
            WorkerReq::Shutdown => break,
            WorkerReq::SubmitAndStep {
                epoch,
                commands,
                trace,
            } => match &mut slot {
                WorkerSlot::Active {
                    runtime,
                    next_seq,
                    unacked,
                } => {
                    if runtime.epoch() != epoch {
                        continue;
                    }
                    if !commands.is_empty() {
                        WorkerSlot::submit_batch(runtime, next_seq, unacked, commands);
                    }
                    let started = Instant::now();
                    let core_tick = if runtime.world().tick < u32::MAX {
                        match trace {
                            profile::StepTraceMode::Core {
                                generation,
                                epoch: prof_epoch,
                            } => Some(
                                profile::CoreTick::record_runtime(runtime, generation, prof_epoch)
                                    .expect("worker core step"),
                            ),
                            profile::StepTraceMode::Phases {
                                generation,
                                epoch: prof_epoch,
                            } => Some(
                                profile::CoreTick::record_phases_runtime(
                                    runtime, generation, prof_epoch,
                                )
                                .expect("worker phase step"),
                            ),
                            profile::StepTraceMode::None => {
                                runtime.step().expect("worker step");
                                None
                            }
                        }
                    } else {
                        None
                    };
                    WorkerSlot::ack_completed(runtime, unacked);
                    let mut frame = acquire_frame(&recycle_rx);
                    runtime.world().export_published_frame_for_epoch(epoch, &mut frame);
                    let step_duration = started.elapsed();
                    if step_tx
                        .send(CompletedWorkerStep {
                            epoch,
                            frame,
                            step_duration,
                            core_tick,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                WorkerSlot::Terminal {
                    sim_state,
                    epoch: term_epoch,
                } => {
                    if *term_epoch != epoch {
                        continue;
                    }
                    for cmd in commands {
                        let _ = sim_state.execute_command(cmd);
                    }
                    let started = Instant::now();
                    if sim_state.tick < u32::MAX {
                        sim_state.step();
                    }
                    let mut frame = acquire_frame(&recycle_rx);
                    sim_state.export_published_frame_for_epoch(epoch, &mut frame);
                    let step_duration = started.elapsed();
                    if step_tx
                        .send(CompletedWorkerStep {
                            epoch,
                            frame,
                            step_duration,
                            core_tick: None,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                WorkerSlot::CheckedOut { .. } => {}
            },
            WorkerReq::DrainPaused {
                epoch,
                commands,
                reply,
            } => {
                let mut out = None;
                match &mut slot {
                    WorkerSlot::Active {
                        runtime,
                        next_seq,
                        unacked,
                    } if runtime.epoch() == epoch => {
                        WorkerSlot::ack_completed(runtime, unacked);
                        if !commands.is_empty() {
                            if runtime.retained() == 0 {
                                for cmd in commands {
                                    let _ = runtime.execute_paused_command(cmd);
                                }
                                let mut frame = acquire_frame(&recycle_rx);
                                runtime.world().export_published_frame_for_epoch(epoch, &mut frame);
                                out = Some(frame);
                            } else {
                                WorkerSlot::submit_batch(runtime, next_seq, unacked, commands);
                            }
                        }
                    }
                    WorkerSlot::Terminal {
                        sim_state,
                        epoch: term_epoch,
                    } if *term_epoch == epoch => {
                        if !commands.is_empty() {
                            for cmd in commands {
                                let _ = sim_state.execute_command(cmd);
                            }
                            let mut frame = acquire_frame(&recycle_rx);
                            sim_state.export_published_frame_for_epoch(epoch, &mut frame);
                            out = Some(frame);
                        }
                    }
                    _ => {}
                }
                let _ = reply.send(out);
            }
            WorkerReq::ConfigureWorkers {
                physics,
                navigation,
                reply,
            } => {
                let ok = match &mut slot {
                    WorkerSlot::Active { runtime, .. } => {
                        runtime.configure_workers(physics, navigation)
                    }
                    WorkerSlot::Terminal { sim_state, .. } => {
                        let p_ok = physics.is_none_or(|w| sim_state.set_physics_workers(w));
                        let n_ok = navigation.is_none_or(|w| sim_state.set_navigation_workers(w));
                        p_ok && n_ok
                    }
                    WorkerSlot::CheckedOut { .. } => true,
                };
                let _ = reply.send(ok);
            }
            WorkerReq::ResetWorld {
                expected_epoch,
                config,
                layout,
                reply,
            } => {
                let prev = std::mem::replace(
                    &mut slot,
                    WorkerSlot::CheckedOut {
                        epoch: expected_epoch,
                    },
                );
                match prev {
                    WorkerSlot::Active {
                        mut runtime,
                        next_seq,
                        unacked,
                    } => match runtime.reset_world(expected_epoch, config, layout, &validator) {
                        Ok(retired) => {
                            let next_epoch = retired.next_epoch;
                            let mut frame = acquire_frame(&recycle_rx);
                            runtime
                                .world()
                                .export_published_frame_for_epoch(next_epoch, &mut frame);
                            slot = WorkerSlot::Active {
                                runtime,
                                next_seq: 0,
                                unacked: Vec::with_capacity(64),
                            };
                            let _ = reply.send(Ok((next_epoch, frame)));
                        }
                        Err(err) => {
                            let msg = match err {
                                ResetError::World(w) => w,
                                other => format!("{other:?}"),
                            };
                            slot = WorkerSlot::Active {
                                runtime,
                                next_seq,
                                unacked,
                            };
                            let _ = reply.send(Err(msg));
                        }
                    },
                    WorkerSlot::Terminal {
                        mut sim_state,
                        epoch,
                    } => {
                        if epoch != expected_epoch {
                            slot = WorkerSlot::Terminal { sim_state, epoch };
                            let _ = reply.send(Err("worker epoch mismatch".into()));
                        } else {
                            let Some(next_epoch) = epoch.checked_add(1) else {
                                slot = WorkerSlot::Terminal { sim_state, epoch };
                                let _ = reply.send(Err("Scene generation exhausted".into()));
                                continue;
                            };
                            match sim_state.reset_world(config, layout, &validator) {
                                Ok(()) => {
                                    let mut next_slot =
                                        WorkerSlot::from_range_any_phase(*sim_state, next_epoch);
                                    let mut frame = acquire_frame(&recycle_rx);
                                    match &mut next_slot {
                                        WorkerSlot::Active { runtime, .. } => {
                                            runtime
                                                .world()
                                                .export_published_frame_for_epoch(next_epoch, &mut frame);
                                        }
                                        WorkerSlot::Terminal { sim_state: s, .. } => {
                                            s.export_published_frame_for_epoch(next_epoch, &mut frame);
                                        }
                                        WorkerSlot::CheckedOut { .. } => unreachable!(),
                                    }
                                    slot = next_slot;
                                    let _ = reply.send(Ok((next_epoch, frame)));
                                }
                                Err(msg) => {
                                    slot = WorkerSlot::Terminal { sim_state, epoch };
                                    let _ = reply.send(Err(msg));
                                }
                            }
                        }
                    }
                    WorkerSlot::CheckedOut { epoch } => {
                        slot = WorkerSlot::CheckedOut { epoch };
                        let _ = reply.send(Err("worker checked out in exclusive mode".into()));
                    }
                }
            }
            WorkerReq::CheckoutExclusive { commands, reply } => {
                let prev = std::mem::replace(&mut slot, WorkerSlot::CheckedOut { epoch: 0 });
                let (live_range, epoch) = match prev {
                    WorkerSlot::Active {
                        mut runtime,
                        mut next_seq,
                        mut unacked,
                    } => {
                        let epoch = runtime.epoch();
                        WorkerSlot::ack_completed(&mut runtime, &mut unacked);
                        if !commands.is_empty() {
                            WorkerSlot::submit_batch(
                                &mut runtime,
                                &mut next_seq,
                                &mut unacked,
                                commands,
                            );
                        }
                        (runtime.into_world_draining_commands(), epoch)
                    }
                    WorkerSlot::Terminal {
                        mut sim_state,
                        epoch,
                    } => {
                        for cmd in commands {
                            let _ = sim_state.execute_command(cmd);
                        }
                        (*sim_state, epoch)
                    }
                    WorkerSlot::CheckedOut { .. } => {
                        panic!("SimWorker already checked out");
                    }
                };
                slot = WorkerSlot::CheckedOut { epoch };
                let _ = reply.send(live_range);
            }
            WorkerReq::CheckinExclusive {
                sim_state,
                epoch,
                reply,
            } => {
                slot = WorkerSlot::from_range_any_phase(*sim_state, epoch);
                let _ = reply.send(());
            }
            WorkerReq::QueryStateHash { reply } => {
                let hash = match &slot {
                    WorkerSlot::Active { runtime, .. } => runtime.world().state_hash(),
                    WorkerSlot::Terminal { sim_state, .. } => sim_state.state_hash(),
                    WorkerSlot::CheckedOut { .. } => 0,
                };
                let _ = reply.send(hash);
            }
        }
    }
}

#[derive(Resource)]
pub(crate) struct SimWorkerClient {
    req_tx: Option<SyncSender<WorkerReq>>,
    step_rx: Mutex<Receiver<CompletedWorkerStep>>,
    recycle_tx: SyncSender<Box<PublishedSimFrame>>,
    handle: Option<JoinHandle<()>>,
    epoch: u64,
    in_flight_count: usize,
    ready_steps: VecDeque<CompletedWorkerStep>,
    exclusive: bool,
}

impl SimWorkerClient {
    pub(crate) fn spawn(authoritative: BlastRange, generation: u64) -> Self {
        let epoch = generation.saturating_add(1);
        let (req_tx, req_rx) = mpsc::sync_channel::<WorkerReq>(16);
        let (step_tx, step_rx) = mpsc::sync_channel::<CompletedWorkerStep>(4);
        let (recycle_tx, recycle_rx) =
            mpsc::sync_channel::<Box<PublishedSimFrame>>(FRAME_POOL_CAPACITY);
        for _ in 0..FRAME_POOL_CAPACITY {
            let _ = recycle_tx.try_send(Box::new(PublishedSimFrame::new()));
        }
        let initial_slot = WorkerSlot::from_range_any_phase(authoritative, epoch);
        let handle = thread::Builder::new()
            .name("rts-sim-worker".into())
            .spawn(move || worker_loop(initial_slot, req_rx, step_tx, recycle_rx))
            .expect("spawn rts-sim-worker thread");
        Self {
            req_tx: Some(req_tx),
            step_rx: Mutex::new(step_rx),
            recycle_tx,
            handle: Some(handle),
            epoch,
            in_flight_count: 0,
            ready_steps: VecDeque::with_capacity(4),
            exclusive: false,
        }
    }

    #[inline]
    pub(crate) fn is_exclusive(&self) -> bool {
        self.exclusive
    }

    pub(crate) fn recycle_frame(&self, frame: Box<PublishedSimFrame>) {
        let _ = self.recycle_tx.try_send(frame);
    }

    fn drain_inflight_discarding(&mut self) {
        while let Some(done) = self.ready_steps.pop_front() {
            self.recycle_frame(done.frame);
        }
        while self.in_flight_count > 0 {
            if let Ok(done) = self.step_rx.get_mut().expect("step_rx lock").recv() {
                self.recycle_frame(done.frame);
            }
            self.in_flight_count -= 1;
        }
        while let Ok(done) = self.step_rx.get_mut().expect("step_rx lock").try_recv() {
            self.recycle_frame(done.frame);
        }
    }

    fn drain_inflight_applying(
        &mut self,
        replica: &mut BlastRange,
        mut gas: Option<&mut render::gas::GasInput>,
        mut prof: Option<&mut profile::Profile>,
    ) {
        self.pump_rx();
        while let Some(mut done) = self.ready_steps.pop_front() {
            if done.epoch == self.epoch {
                let unit_start: Vec<_> = replica.units.iter().map(|u| u.removed.len()).collect();
                replica.apply_published_frame(&mut done.frame);
                if let Some(g) = gas.as_deref_mut() {
                    super::apply_terrain(replica, g, &unit_start);
                }
                if let Some(p) = prof.as_deref_mut() {
                    p.record_worker_step(done.step_duration, done.core_tick);
                }
            }
            self.recycle_frame(done.frame);
        }
        while self.in_flight_count > 0 {
            if let Ok(mut done) = self.step_rx.get_mut().expect("step_rx lock").recv() {
                if done.epoch == self.epoch {
                    let unit_start: Vec<_> =
                        replica.units.iter().map(|u| u.removed.len()).collect();
                    replica.apply_published_frame(&mut done.frame);
                    if let Some(g) = gas.as_deref_mut() {
                        super::apply_terrain(replica, g, &unit_start);
                    }
                    if let Some(p) = prof.as_deref_mut() {
                        p.record_worker_step(done.step_duration, done.core_tick);
                    }
                }
                self.recycle_frame(done.frame);
            }
            self.in_flight_count -= 1;
        }
    }

    #[cfg(test)]
    pub(crate) fn enter_exclusive(&mut self, scene: &mut Scene) {
        self.enter_exclusive_presenting(scene, None, None);
    }

    pub(crate) fn enter_exclusive_presenting(
        &mut self,
        scene: &mut Scene,
        gas: Option<&mut render::gas::GasInput>,
        prof: Option<&mut profile::Profile>,
    ) {
        if self.exclusive {
            return;
        }
        self.drain_inflight_applying(&mut scene.sim, gas, prof);
        let commands = scene.sim.take_client_outbox();
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.req_tx
            .as_ref()
            .expect("sim worker alive")
            .send(WorkerReq::CheckoutExclusive {
                commands,
                reply: reply_tx,
            })
            .expect("checkout exclusive send");
        let mut live_range = reply_rx.recv().expect("checkout exclusive recv");
        live_range.set_replica_mode(false);
        live_range.enable_client_outbox(false);
        scene.replace_sim(live_range);
        scene.acc = 0.0;
        self.exclusive = true;
    }

    pub(crate) fn authoritative_state_hash(&mut self, sim: &BlastRange) -> u64 {
        if self.exclusive {
            return sim.state_hash();
        }
        self.drain_inflight_discarding();
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.req_tx
            .as_ref()
            .expect("sim worker alive")
            .send(WorkerReq::QueryStateHash { reply: reply_tx })
            .expect("query state hash send");
        reply_rx.recv().expect("query state hash recv")
    }

    pub(crate) fn leave_exclusive(&mut self, scene: &mut Scene) {
        if !self.exclusive {
            return;
        }
        let forked = scene
            .sim
            .fork_for_worker()
            .expect("fork range on leaving exclusive mode");
        let epoch = scene.generation.saturating_add(1);
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.req_tx
            .as_ref()
            .expect("sim worker alive")
            .send(WorkerReq::CheckinExclusive {
                sim_state: Box::new(forked),
                epoch,
                reply: reply_tx,
            })
            .expect("checkin exclusive send");
        reply_rx.recv().expect("checkin exclusive recv");
        self.epoch = epoch;
        scene.sim.set_replica_mode(true);
        scene.sim.enable_client_outbox(true);
        self.exclusive = false;
    }

    pub(crate) fn configure_workers(&mut self, physics: Option<usize>, navigation: Option<usize>) {
        if self.exclusive || (physics.is_none() && navigation.is_none()) {
            return;
        }
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.req_tx
            .as_ref()
            .expect("sim worker alive")
            .send(WorkerReq::ConfigureWorkers {
                physics,
                navigation,
                reply: reply_tx,
            })
            .expect("configure workers send");
        assert!(
            reply_rx.recv().expect("configure workers recv"),
            "worker pool configuration failed"
        );
    }

    pub(crate) fn reset_world(
        &mut self,
        replica: &mut BlastRange,
        config: ExplosionConfig,
        layout: Option<RangeLayout>,
        validator: &Validator,
    ) -> Result<(), String> {
        if self.exclusive {
            return replica.reset_world(config, layout, validator);
        }
        self.drain_inflight_discarding();
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.req_tx
            .as_ref()
            .expect("sim worker alive")
            .send(WorkerReq::ResetWorld {
                expected_epoch: self.epoch,
                config,
                layout: layout.clone(),
                reply: reply_tx,
            })
            .expect("reset world send");
        let (next_epoch, mut frame) = reply_rx.recv().expect("reset world recv")?;
        replica
            .reset_world(config, layout, validator)
            .expect("worker-validated layout must reset replica cleanly");
        replica.set_replica_mode(true);
        replica.enable_client_outbox(true);
        let _ = replica.take_client_outbox();
        self.epoch = next_epoch;
        replica.apply_published_frame(&mut frame);
        self.recycle_frame(frame);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn drain_paused_outbox(&mut self, replica: &mut BlastRange) {
        self.drain_paused_outbox_presenting(replica, None, None);
    }

    pub(crate) fn drain_paused_outbox_presenting(
        &mut self,
        replica: &mut BlastRange,
        mut gas: Option<&mut render::gas::GasInput>,
        prof: Option<&mut profile::Profile>,
    ) {
        if self.exclusive {
            return;
        }
        self.pump_rx();
        if !replica.has_client_outbox_pending() {
            return;
        }
        if self.in_flight_count > 0 || !self.ready_steps.is_empty() {
            self.drain_inflight_applying(replica, gas.as_deref_mut(), prof);
        }
        let commands = replica.take_client_outbox();
        if commands.is_empty() {
            return;
        }
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.req_tx
            .as_ref()
            .expect("sim worker alive")
            .send(WorkerReq::DrainPaused {
                epoch: self.epoch,
                commands,
                reply: reply_tx,
            })
            .expect("drain paused send");
        if let Some(mut frame) = reply_rx.recv().expect("drain paused recv") {
            let unit_start: Vec<_> = replica.units.iter().map(|u| u.removed.len()).collect();
            replica.apply_published_frame(&mut frame);
            if let Some(g) = gas {
                super::apply_terrain(replica, g, &unit_start);
            }
            self.recycle_frame(frame);
        }
    }

    fn launch_step(&mut self, commands: Vec<Command>, trace: profile::StepTraceMode) {
        debug_assert!(self.in_flight_count + self.ready_steps.len() < 4);
        self.req_tx
            .as_ref()
            .expect("sim worker alive")
            .send(WorkerReq::SubmitAndStep {
                epoch: self.epoch,
                commands,
                trace,
            })
            .expect("submit and step send");
        self.in_flight_count += 1;
    }

    fn pump_rx(&mut self) {
        while self.in_flight_count > 0 {
            match self.step_rx.get_mut().expect("step_rx lock").try_recv() {
                Ok(done) => {
                    self.in_flight_count -= 1;
                    if done.epoch == self.epoch {
                        self.ready_steps.push_back(done);
                    } else {
                        self.recycle_frame(done.frame);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    panic!("rts-sim-worker channel disconnected unexpectedly");
                }
            }
        }
    }

    /// Ensures up to `max_buffered` (`1` normally, `2` when near or past the
    /// next `50 ms` deadline) steps are queued/ready so `SimWorker` transitions
    /// back-to-back with zero idle bubble. Never blocks `Main`.
    pub(crate) fn ensure_lookahead_bounded(
        &mut self,
        replica: &mut BlastRange,
        trace: profile::StepTraceMode,
        max_buffered: usize,
    ) {
        if self.exclusive || replica.tick == u32::MAX {
            return;
        }
        self.pump_rx();
        let cap = max_buffered.clamp(1, 2);
        while self.in_flight_count + self.ready_steps.len() < cap {
            let commands = replica.take_client_outbox();
            self.launch_step(commands, trace);
        }
    }

    #[cfg(test)]
    pub(crate) fn ensure_lookahead(
        &mut self,
        replica: &mut BlastRange,
        trace: profile::StepTraceMode,
    ) {
        self.ensure_lookahead_bounded(replica, trace, 1);
    }

    /// Non-blocking poll for `Realtime` mode: returns `Some` iff a completed
    /// step is ready, leaving `Main` completely unblocked otherwise.
    pub(crate) fn take_ready_realtime(&mut self) -> Option<CompletedWorkerStep> {
        if self.exclusive {
            return None;
        }
        self.pump_rx();
        self.ready_steps.pop_front()
    }

    /// Hard synchronous 1-tick barrier for offline capture (`--shots`, `--capture`)
    /// and single-step mode.
    pub(crate) fn step_blocking(
        &mut self,
        replica: &mut BlastRange,
        trace: profile::StepTraceMode,
    ) -> CompletedWorkerStep {
        self.pump_rx();
        if let Some(done) = self.ready_steps.pop_front() {
            return done;
        }
        if self.in_flight_count == 0 {
            let commands = replica.take_client_outbox();
            self.launch_step(commands, trace);
        }
        loop {
            let done = self
                .step_rx
                .get_mut()
                .expect("step_rx lock")
                .recv()
                .expect("step_blocking recv");
            self.in_flight_count -= 1;
            if done.epoch == self.epoch {
                return done;
            }
            self.recycle_frame(done.frame);
            if self.in_flight_count == 0 {
                let commands = replica.take_client_outbox();
                self.launch_step(commands, trace);
            }
        }
    }
}

impl Drop for SimWorkerClient {
    fn drop(&mut self) {
        if let Some(tx) = self.req_tx.take() {
            let _ = tx.send(WorkerReq::Shutdown);
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::blast::battle::{commands::BattleLifecycle, Order};

    fn small_arena() -> BlastRange {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        layout.size = [640, 192, 640];
        layout.blocks.clear();
        layout.shields.clear();
        layout.course = None;
        layout.clear_min = [64, 64];
        layout.clear_max = [600, 600];
        layout.units = vec![
            modding::range::RangeUnitDef {
                weapon: None,
                kind: modding::range::RangeUnitKind::Tank,
                at: [200, 16, 300],
                allied: true,
            },
            modding::range::RangeUnitDef {
                weapon: None,
                kind: modding::range::RangeUnitKind::Tank,
                at: [420, 16, 300],
                allied: false,
            },
        ];
        BlastRange::with_layout(super::super::config(false, false), layout).unwrap()
    }

    #[test]
    fn sim_worker_matches_direct_authoritative_execution_across_commands_and_resets() {
        let mut direct = small_arena();
        let mut replica = direct.fork_for_worker().unwrap();
        let worker_copy = replica.fork_for_worker().unwrap();
        replica.set_replica_mode(true);
        replica.enable_client_outbox(true);
        let mut client = SimWorkerClient::spawn(worker_copy, 0);

        // Paused setup commands (Autonomy + StartBattle) drain at tick 0 before stepping.
        let _ = replica.execute_battle_lifecycle(BattleLifecycle::Autonomy { enabled: true });
        replica.start_battle().unwrap();
        client.drain_paused_outbox(&mut replica);

        let _ = direct.execute_battle_lifecycle(BattleLifecycle::Autonomy { enabled: true });
        direct.start_battle().unwrap();

        for step in 0..40 {
            if step == 10 {
                assert!(direct.battle_order(0, Order::Move, Some([300, 320])));
                assert!(replica.battle_order(0, Order::Move, Some([300, 320])));
            }
            direct.step();
            let mut done = client.step_blocking(&mut replica, profile::StepTraceMode::None);
            replica.apply_published_frame(&mut done.frame);
            client.recycle_frame(done.frame);
            assert_eq!(replica.tick, direct.tick);
            assert_eq!(replica.units[0].motion.pos, direct.units[0].motion.pos);
            assert_eq!(replica.units[1].motion.pos, direct.units[1].motion.pos);
            assert_eq!(replica.battle.actors[0].order, direct.battle.actors[0].order);
        }

        // Verify synchronous reset_world retires old epoch and starts clean generation.
        let validator = Validator::default();
        let cfg = replica.config;
        let layout = replica.layout.clone();
        client
            .reset_world(&mut replica, cfg, layout.clone(), &validator)
            .unwrap();
        direct.reset_world(cfg, layout, &validator).unwrap();
        assert_eq!(replica.tick, 0);
        assert_eq!(replica.battle.phase, direct.battle.phase);
    }

    #[test]
    fn sim_worker_pipelined_lookahead_and_exclusive_roundtrip_preserve_state() {
        let initial = small_arena();
        let workshop = super::super::Workshop::new(initial.layout.clone(), false);
        let mut app = super::super::panel::hud::tests::app_with_scene(initial, workshop);
        let worker_copy = app
            .world()
            .resource::<Scene>()
            .sim
            .fork_for_worker()
            .unwrap();
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.set_replica_mode(true);
            scene.sim.enable_client_outbox(true);
        }
        let mut client = SimWorkerClient::spawn(worker_copy, 0);

        // Launch 1-tick lookahead and wait until take_ready_realtime resolves.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            client.ensure_lookahead(&mut scene.sim, profile::StepTraceMode::None);
        }
        let mut done = loop {
            if let Some(d) = client.take_ready_realtime() {
                break d;
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.apply_published_frame(&mut done.frame);
            client.recycle_frame(done.frame);
            assert_eq!(scene.sim.tick, 1);

            // Checkout exclusive mode, step directly on Main, and check back in.
            client.enter_exclusive(&mut scene);
            assert!(client.is_exclusive());
            scene.sim.step();
            assert_eq!(scene.sim.tick, 2);
            let pos_at_2 = scene.sim.units[0].motion.pos;

            client.leave_exclusive(&mut scene);
            assert!(!client.is_exclusive());
            assert_eq!(scene.sim.tick, 2);
            assert_eq!(scene.sim.units[0].motion.pos, pos_at_2);

            let mut done3 = client.step_blocking(&mut scene.sim, profile::StepTraceMode::None);
            scene.sim.apply_published_frame(&mut done3.frame);
            client.recycle_frame(done3.frame);
            assert_eq!(scene.sim.tick, 3);
        }
    }

    #[test]
    fn paused_outbox_flushes_inflight_lookahead_without_overwriting_paused_order() {
        let mut direct = small_arena();
        let _ = direct.execute_battle_lifecycle(BattleLifecycle::Autonomy { enabled: true });
        direct.start_battle().unwrap();

        let mut replica = direct.build_replica().unwrap();
        let worker_copy = direct.fork_for_worker().unwrap();
        let mut client = SimWorkerClient::spawn(worker_copy, 0);

        // Queue 1 lookahead step (advances worker 0 -> 1), then immediately pause and issue an order!
        client.ensure_lookahead(&mut replica, profile::StepTraceMode::None);
        assert!(replica.battle_order(0, Order::Move, Some([310, 320])));
        client.drain_paused_outbox(&mut replica);

        // Direct oracle: step 0 -> 1, then apply paused order at tick 1.
        direct.step();
        assert!(direct.battle_order(0, Order::Move, Some([310, 320])));

        assert_eq!(replica.tick, 1);
        assert_eq!(replica.battle.actors[0].order, Order::Move);
        assert_eq!(
            client.authoritative_state_hash(&replica),
            direct.state_hash()
        );

        // Resuming and stepping 1 -> 2 must preserve the paused order identically!
        direct.step();
        let mut done2 = client.step_blocking(&mut replica, profile::StepTraceMode::None);
        replica.apply_published_frame(&mut done2.frame);
        client.recycle_frame(done2.frame);
        assert_eq!(replica.tick, 2);
        assert_eq!(replica.units[0].motion.pos, direct.units[0].motion.pos);
        assert_eq!(
            client.authoritative_state_hash(&replica),
            direct.state_hash()
        );
    }
}
