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
        runtime::{
            AdmissionError, CheckedOutIngress, CommandId, CommandRuntime, Envelope, Limits,
            ResetError,
        },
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
    pub advanced: bool,
}

pub(crate) struct CheckedOutWorkerState {
    ingress: CheckedOutIngress,
    next_seq: u64,
    pending_commands: VecDeque<Command>,
}

impl CheckedOutWorkerState {
    pub(crate) fn rebind_epoch(&mut self, next_epoch: u64) {
        self.ingress.rebind_epoch(next_epoch);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SubmitStatus {
    AllAccepted,
    DeferredFull,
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
        reply: SyncSender<(BlastRange, Option<CheckedOutWorkerState>)>,
    },
    CheckinExclusive {
        sim_state: Box<BlastRange>,
        epoch: u64,
        state: Option<CheckedOutWorkerState>,
        reply: SyncSender<()>,
    },
    QueryStateHash {
        reply: SyncSender<(u64, u32, u64)>,
    },
    Shutdown,
}

enum WorkerSlot {
    Active {
        runtime: CommandRuntime,
        next_seq: u64,
        unacked: Vec<CommandId>,
        pending_commands: VecDeque<Command>,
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
                pending_commands: VecDeque::new(),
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
        pending_commands: &mut VecDeque<Command>,
        commands: Vec<Command>,
    ) -> SubmitStatus {
        pending_commands.extend(commands);
        Self::ack_completed(runtime, unacked);
        let epoch = runtime.epoch();
        let requested_tick = runtime.world().tick;
        while let Some(&command) = pending_commands.front() {
            let seq = *next_seq;
            match runtime.submit(Envelope {
                epoch,
                producer: 0,
                sequence: seq,
                requested_tick,
                command,
            }) {
                Ok(receipt) => {
                    let _ = pending_commands.pop_front();
                    *next_seq = seq.saturating_add(1);
                    unacked.push(receipt.id);
                }
                Err(AdmissionError::Sequence { expected }) => {
                    *next_seq = expected;
                    match runtime.submit(Envelope {
                        epoch,
                        producer: 0,
                        sequence: expected,
                        requested_tick,
                        command,
                    }) {
                        Ok(receipt) => {
                            let _ = pending_commands.pop_front();
                            *next_seq = expected.saturating_add(1);
                            unacked.push(receipt.id);
                        }
                        Err(AdmissionError::Full) => return SubmitStatus::DeferredFull,
                        Err(_) => {
                            let _ = pending_commands.pop_front();
                        }
                    }
                }
                Err(AdmissionError::Full) => {
                    Self::ack_completed(runtime, unacked);
                    match runtime.submit(Envelope {
                        epoch,
                        producer: 0,
                        sequence: *next_seq,
                        requested_tick,
                        command,
                    }) {
                        Ok(receipt) => {
                            let _ = pending_commands.pop_front();
                            *next_seq = next_seq.saturating_add(1);
                            unacked.push(receipt.id);
                        }
                        Err(AdmissionError::Full) => return SubmitStatus::DeferredFull,
                        Err(_) => {
                            let _ = pending_commands.pop_front();
                        }
                    }
                }
                Err(
                    AdmissionError::Epoch
                    | AdmissionError::Producer
                    | AdmissionError::PastTick
                    | AdmissionError::Exhausted
                    | AdmissionError::Plan(_),
                ) => {
                    // Retire terminal admission errors immediately so they never
                    // block subsequent commands or spin in an infinite retry loop.
                    let _ = pending_commands.pop_front();
                }
            }
        }
        SubmitStatus::AllAccepted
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
                    pending_commands,
                } => {
                    if runtime.epoch() != epoch {
                        continue;
                    }
                    let status = if !commands.is_empty() || !pending_commands.is_empty() {
                        WorkerSlot::submit_batch(
                            runtime,
                            next_seq,
                            unacked,
                            pending_commands,
                            commands,
                        )
                    } else {
                        SubmitStatus::AllAccepted
                    };
                    let can_advance = (status == SubmitStatus::AllAccepted
                        || runtime.current_tick_saturated())
                        && runtime.world().tick < u32::MAX;
                    let started = Instant::now();
                    let core_tick = if can_advance {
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
                    if can_advance && !pending_commands.is_empty() {
                        let _ = WorkerSlot::submit_batch(
                            runtime,
                            next_seq,
                            unacked,
                            pending_commands,
                            Vec::new(),
                        );
                    }
                    let mut frame = acquire_frame(&recycle_rx);
                    runtime.world().export_published_frame_for_epoch(epoch, &mut frame);
                    let step_duration = if can_advance {
                        started.elapsed()
                    } else {
                        Duration::ZERO
                    };
                    if step_tx
                        .send(CompletedWorkerStep {
                            epoch,
                            frame,
                            step_duration,
                            core_tick,
                            advanced: can_advance,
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
                    let advanced = sim_state.tick < u32::MAX;
                    let core_tick = if advanced {
                        match trace {
                            profile::StepTraceMode::Core {
                                generation,
                                epoch: prof_epoch,
                            } => Some(profile::CoreTick::record(sim_state, generation, prof_epoch)),
                            profile::StepTraceMode::Phases {
                                generation,
                                epoch: prof_epoch,
                            } => Some(profile::CoreTick::record_phases(
                                sim_state, generation, prof_epoch,
                            )),
                            profile::StepTraceMode::None => {
                                sim_state.step();
                                None
                            }
                        }
                    } else {
                        None
                    };
                    let mut frame = acquire_frame(&recycle_rx);
                    sim_state.export_published_frame_for_epoch(epoch, &mut frame);
                    let step_duration = if advanced {
                        started.elapsed()
                    } else {
                        Duration::ZERO
                    };
                    if step_tx
                        .send(CompletedWorkerStep {
                            epoch,
                            frame,
                            step_duration,
                            core_tick,
                            advanced,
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
                        pending_commands,
                    } if runtime.epoch() == epoch => {
                        WorkerSlot::ack_completed(runtime, unacked);
                        if !commands.is_empty() || !pending_commands.is_empty() {
                            if runtime.retained() == 0 && pending_commands.is_empty() {
                                let mut remaining = Vec::new();
                                let mut executed_any = false;
                                let mut iter = commands.into_iter();
                                while let Some(cmd) = iter.next() {
                                    match runtime.execute_paused_command(cmd) {
                                        Ok(_) => executed_any = true,
                                        Err(_) => {
                                            remaining.push(cmd);
                                            remaining.extend(iter);
                                            break;
                                        }
                                    }
                                }
                                if !remaining.is_empty() {
                                    let _ = WorkerSlot::submit_batch(
                                        runtime,
                                        next_seq,
                                        unacked,
                                        pending_commands,
                                        remaining,
                                    );
                                }
                                if executed_any {
                                    let mut frame = acquire_frame(&recycle_rx);
                                    runtime
                                        .world()
                                        .export_published_frame_for_epoch(epoch, &mut frame);
                                    out = Some(frame);
                                }
                            } else {
                                let _ = WorkerSlot::submit_batch(
                                    runtime,
                                    next_seq,
                                    unacked,
                                    pending_commands,
                                    commands,
                                );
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
                        pending_commands,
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
                                pending_commands: VecDeque::new(),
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
                                pending_commands,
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
                let (live_range, epoch, saved_state) = match prev {
                    WorkerSlot::Active {
                        mut runtime,
                        mut next_seq,
                        mut unacked,
                        mut pending_commands,
                    } => {
                        let epoch = runtime.epoch();
                        WorkerSlot::ack_completed(&mut runtime, &mut unacked);
                        if !commands.is_empty() || !pending_commands.is_empty() {
                            let _ = WorkerSlot::submit_batch(
                                &mut runtime,
                                &mut next_seq,
                                &mut unacked,
                                &mut pending_commands,
                                commands,
                            );
                        }
                        let (world, ingress) = runtime.into_exclusive();
                        (
                            world,
                            epoch,
                            Some(CheckedOutWorkerState {
                                ingress,
                                next_seq,
                                pending_commands,
                            }),
                        )
                    }
                    WorkerSlot::Terminal {
                        mut sim_state,
                        epoch,
                    } => {
                        for cmd in commands {
                            let _ = sim_state.execute_command(cmd);
                        }
                        (*sim_state, epoch, None)
                    }
                    WorkerSlot::CheckedOut { .. } => {
                        panic!("SimWorker already checked out");
                    }
                };
                slot = WorkerSlot::CheckedOut { epoch };
                let _ = reply.send((live_range, saved_state));
            }
            WorkerReq::CheckinExclusive {
                mut sim_state,
                epoch,
                state,
                reply,
            } => {
                sim_state.set_replica_mode(false);
                sim_state.enable_client_outbox(false);
                slot = if let Some(saved) = state.filter(|s| s.ingress.epoch() == epoch) {
                    if let Some((mut runtime, mut unacked)) =
                        CommandRuntime::from_exclusive(*sim_state, epoch, saved.ingress)
                    {
                        let mut next_seq = saved.next_seq;
                        let mut pending_commands = saved.pending_commands;
                        if !pending_commands.is_empty() {
                            let _ = WorkerSlot::submit_batch(
                                &mut runtime,
                                &mut next_seq,
                                &mut unacked,
                                &mut pending_commands,
                                Vec::new(),
                            );
                        }
                        WorkerSlot::Active {
                            runtime,
                            next_seq,
                            unacked,
                            pending_commands,
                        }
                    } else {
                        panic!("checkin exclusive expected non-terminal compatible range");
                    }
                } else {
                    WorkerSlot::from_range_any_phase(*sim_state, epoch)
                };
                let _ = reply.send(());
            }
            WorkerReq::QueryStateHash { reply } => {
                let info = match &slot {
                    WorkerSlot::Active { runtime, .. } => (
                        runtime.epoch(),
                        runtime.world().tick,
                        runtime.world().state_hash(),
                    ),
                    WorkerSlot::Terminal { sim_state, epoch } => {
                        (*epoch, sim_state.tick, sim_state.state_hash())
                    }
                    WorkerSlot::CheckedOut { epoch } => (*epoch, 0, 0),
                };
                let _ = reply.send(info);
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
    checked_out_state: Option<CheckedOutWorkerState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrainedStepPhase {
    BeforeAdvanced,
    AfterApply { advanced: bool },
    AfterTerrain { advanced: bool },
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
            checked_out_state: None,
        }
    }

    #[inline]
    pub(crate) fn is_exclusive(&self) -> bool {
        self.exclusive
    }

    pub(crate) fn recycle_frame(&self, frame: Box<PublishedSimFrame>) {
        let _ = self.recycle_tx.try_send(frame);
    }

    pub(crate) fn take_checked_out_state(&mut self) -> Option<CheckedOutWorkerState> {
        self.checked_out_state.take()
    }

    pub(crate) fn restore_checked_out_state(&mut self, state: CheckedOutWorkerState) {
        self.checked_out_state = Some(state);
    }

    pub(crate) fn drain_inflight_observing(
        &mut self,
        replica: &mut BlastRange,
        gas: Option<&mut render::gas::GasInput>,
        prof: Option<&mut profile::Profile>,
        streaming: Option<(&mut super::streaming::Streaming, u64)>,
    ) -> u32 {
        self.drain_inflight_with_hooks(replica, gas, prof, streaming, |_, _, _| {})
    }

    pub(crate) fn drain_inflight_with_hooks(
        &mut self,
        replica: &mut BlastRange,
        gas: Option<&mut render::gas::GasInput>,
        prof: Option<&mut profile::Profile>,
        streaming: Option<(&mut super::streaming::Streaming, u64)>,
        on_step: impl FnMut(DrainedStepPhase, &mut BlastRange, Option<&mut render::gas::GasInput>),
    ) -> u32 {
        self.drain_inflight_with_deferred_profile(replica, gas, prof, None, streaming, on_step)
    }

    pub(crate) fn drain_inflight_with_deferred_profile(
        &mut self,
        replica: &mut BlastRange,
        mut gas: Option<&mut render::gas::GasInput>,
        mut prof: Option<&mut profile::Profile>,
        mut deferred_prof: Option<&mut Vec<(std::time::Duration, Option<profile::CoreTick>)>>,
        mut streaming: Option<(&mut super::streaming::Streaming, u64)>,
        mut on_step: impl FnMut(DrainedStepPhase, &mut BlastRange, Option<&mut render::gas::GasInput>),
    ) -> u32 {
        let mut advanced_steps = 0u32;
        self.pump_rx();
        let mut apply_done = |done: &mut CompletedWorkerStep| {
            if done.advanced {
                on_step(DrainedStepPhase::BeforeAdvanced, replica, gas.as_deref_mut());
            }
            let unit_start: Vec<_> = replica.units.iter().map(|u| u.removed.len()).collect();
            replica.apply_published_frame(&mut done.frame);
            on_step(
                DrainedStepPhase::AfterApply {
                    advanced: done.advanced,
                },
                replica,
                gas.as_deref_mut(),
            );
            if let Some(g) = gas.as_deref_mut() {
                let patch_start = g.terrain_dirty.len();
                super::apply_terrain(replica, g, &unit_start);
                on_step(
                    DrainedStepPhase::AfterTerrain {
                        advanced: done.advanced,
                    },
                    replica,
                    Some(g),
                );
                if let Some((s, gen)) = streaming.as_mut() {
                    s.observe(replica, *gen, &g.terrain_dirty[patch_start..]);
                }
            } else {
                on_step(
                    DrainedStepPhase::AfterTerrain {
                        advanced: done.advanced,
                    },
                    replica,
                    None,
                );
            }
            if done.advanced {
                advanced_steps += 1;
                if let Some(p) = prof.as_deref_mut() {
                    p.record_worker_step(done.step_duration, done.core_tick.take());
                } else if let Some(buf) = deferred_prof.as_deref_mut() {
                    buf.push((done.step_duration, done.core_tick.take()));
                }
            }
        };
        while let Some(mut done) = self.ready_steps.pop_front() {
            if done.epoch == self.epoch {
                apply_done(&mut done);
            }
            self.recycle_frame(done.frame);
        }
        while self.in_flight_count > 0 {
            if let Ok(mut done) = self.step_rx.get_mut().expect("step_rx lock").recv() {
                if done.epoch == self.epoch {
                    apply_done(&mut done);
                }
                self.recycle_frame(done.frame);
            }
            self.in_flight_count -= 1;
        }
        advanced_steps
    }

    pub(crate) fn before_exclusive_step(&mut self, sim: &mut BlastRange, generation: u64) {
        let expected_epoch = generation.saturating_add(1);
        let Some(state) = self.checked_out_state.as_mut() else {
            return;
        };
        if state.ingress.epoch() != expected_epoch {
            self.checked_out_state = None;
            return;
        }
        state.ingress.before_step_with_pending(
            sim,
            expected_epoch,
            &mut state.next_seq,
            &mut state.pending_commands,
        );
    }

    pub(crate) fn after_exclusive_step(&mut self, sim: &mut BlastRange, generation: u64) {
        let expected_epoch = generation.saturating_add(1);
        let Some(state) = self.checked_out_state.as_mut() else {
            return;
        };
        if state.ingress.epoch() != expected_epoch {
            self.checked_out_state = None;
            return;
        }
        state.ingress.after_step_with_pending(
            sim,
            expected_epoch,
            &mut state.next_seq,
            &mut state.pending_commands,
        );
    }

    #[cfg(test)]
    pub(crate) fn enter_exclusive(&mut self, scene: &mut Scene) {
        self.enter_exclusive_presenting(scene, None, None);
    }

    #[cfg(test)]
    pub(crate) fn enter_exclusive_presenting(
        &mut self,
        scene: &mut Scene,
        gas: Option<&mut render::gas::GasInput>,
        prof: Option<&mut profile::Profile>,
    ) {
        self.enter_exclusive_observing(scene, gas, prof, None);
    }

    #[cfg(test)]
    pub(crate) fn enter_exclusive_observing(
        &mut self,
        scene: &mut Scene,
        gas: Option<&mut render::gas::GasInput>,
        prof: Option<&mut profile::Profile>,
        streaming: Option<&mut super::streaming::Streaming>,
    ) {
        let _ = self.enter_exclusive_with_hooks(scene, gas, prof, streaming, |_, _, _| {});
    }

    pub(crate) fn enter_exclusive_with_hooks(
        &mut self,
        scene: &mut Scene,
        gas: Option<&mut render::gas::GasInput>,
        prof: Option<&mut profile::Profile>,
        streaming: Option<&mut super::streaming::Streaming>,
        on_step: impl FnMut(DrainedStepPhase, &mut BlastRange, Option<&mut render::gas::GasInput>),
    ) -> u32 {
        if self.exclusive {
            return 0;
        }
        let gen = scene.generation;
        let drained = self.drain_inflight_with_hooks(
            &mut scene.sim,
            gas,
            prof,
            streaming.map(|s| (s, gen)),
            on_step,
        );
        let pending_pulverized = std::mem::take(&mut scene.sim.matter.pulverized_visual);
        let pending_burned = std::mem::take(&mut scene.sim.heat.burned_visual);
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
        let (mut live_range, checked_out_state) = reply_rx.recv().expect("checkout exclusive recv");
        // `drain_inflight_with_hooks` already synchronized `scene.sim` to `live_range.tick`,
        // so `pending_*` holds exclusively the unconsumed visual events; overwrite
        // `live_range`'s worker-side buffers so already-rendered events cannot replay.
        live_range.matter.pulverized_visual = pending_pulverized;
        live_range.heat.burned_visual = pending_burned;
        if live_range.heat.burned_visual.is_empty() {
            live_range.heat.burned.clear();
        }
        live_range.set_replica_mode(false);
        live_range.enable_client_outbox(false);
        scene.replace_sim(live_range);
        if drained > 0 {
            if scene.realtime {
                scene.acc =
                    (scene.acc - drained as f32 / sim_core::TICKS_PER_SECOND as f32).max(0.0);
            }
            scene.frame += drained;
        }
        self.checked_out_state = checked_out_state;
        self.exclusive = true;
        drained
    }

    pub(crate) fn authoritative_state_hash(&mut self, sim: &BlastRange) -> u64 {
        if self.exclusive {
            return sim.state_hash();
        }
        self.pump_rx();
        assert!(
            self.in_flight_count == 0 && self.ready_steps.is_empty(),
            "authoritative_state_hash requires drained lookahead before querying worker"
        );
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.req_tx
            .as_ref()
            .expect("sim worker alive")
            .send(WorkerReq::QueryStateHash { reply: reply_tx })
            .expect("query state hash send");
        let (worker_epoch, worker_tick, hash) = reply_rx.recv().expect("query state hash recv");
        assert_eq!(
            (worker_epoch, worker_tick),
            (self.epoch, sim.tick),
            "worker state hash identity ({worker_epoch}, {worker_tick}) != client ({}, {})",
            self.epoch,
            sim.tick
        );
        hash
    }

    pub(crate) fn leave_exclusive(&mut self, scene: &mut Scene) {
        if !self.exclusive {
            return;
        }
        let epoch = scene.generation.saturating_add(1);
        let state = self
            .checked_out_state
            .take()
            .filter(|s| {
                s.ingress.epoch() == epoch
                    && (!scene.sim.battle_mode()
                        || matches!(
                            scene.sim.battle.phase,
                            sim_core::blast::battle::Phase::Setup
                                | sim_core::blast::battle::Phase::Fighting
                        ))
            });
        let forked = scene
            .sim
            .fork_for_worker()
            .expect("fork range on leaving exclusive mode");
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.req_tx
            .as_ref()
            .expect("sim worker alive")
            .send(WorkerReq::CheckinExclusive {
                sim_state: Box::new(forked),
                epoch,
                state,
                reply: reply_tx,
            })
            .expect("checkin exclusive send");
        reply_rx.recv().expect("checkin exclusive recv");
        self.epoch = epoch;
        scene.sim.matter.last_published_visual_key = Some((epoch, scene.sim.tick));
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

    #[cfg(test)]
    pub(crate) fn reset_world_for_test(
        &mut self,
        replica: &mut BlastRange,
        config: ExplosionConfig,
        layout: Option<RangeLayout>,
        validator: &Validator,
    ) -> Result<(), String> {
        self.reset_world(replica, config, layout, validator, None, None)
    }

    #[cfg(test)]
    pub(crate) fn reset_world(
        &mut self,
        replica: &mut BlastRange,
        config: ExplosionConfig,
        layout: Option<RangeLayout>,
        validator: &Validator,
        gas: Option<&mut render::gas::GasInput>,
        prof: Option<&mut profile::Profile>,
    ) -> Result<(), String> {
        self.reset_world_observing(replica, config, layout, validator, gas, prof, None)
    }

    pub(crate) fn reset_world_observing(
        &mut self,
        replica: &mut BlastRange,
        config: ExplosionConfig,
        layout: Option<RangeLayout>,
        validator: &Validator,
        gas: Option<&mut render::gas::GasInput>,
        prof: Option<&mut profile::Profile>,
        streaming: Option<(&mut super::streaming::Streaming, u64)>,
    ) -> Result<(), String> {
        if self.exclusive {
            let res = replica.reset_world(config, layout, validator);
            if res.is_ok() {
                self.checked_out_state = None;
            }
            return res;
        }
        self.drain_inflight_observing(replica, gas, prof, streaming);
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
        self.checked_out_state = None;
        self.epoch = next_epoch;
        replica.apply_published_frame(&mut frame);
        self.recycle_frame(frame);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn drain_paused_outbox(&mut self, replica: &mut BlastRange) {
        let _ = self.drain_paused_outbox_with_hooks(replica, None, None, None, false, |_, _, _| {});
    }

    pub(crate) fn drain_paused_outbox_observing(
        &mut self,
        replica: &mut BlastRange,
        gas: Option<&mut render::gas::GasInput>,
        prof: Option<&mut profile::Profile>,
        streaming: Option<(&mut super::streaming::Streaming, u64)>,
    ) {
        let _ =
            self.drain_paused_outbox_with_hooks(replica, gas, prof, streaming, false, |_, _, _| {});
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn drain_paused_outbox_with_hooks(
        &mut self,
        replica: &mut BlastRange,
        mut gas: Option<&mut render::gas::GasInput>,
        prof: Option<&mut profile::Profile>,
        mut streaming: Option<(&mut super::streaming::Streaming, u64)>,
        drain_idle_lookahead: bool,
        on_step: impl FnMut(DrainedStepPhase, &mut BlastRange, Option<&mut render::gas::GasInput>),
    ) -> u32 {
        if self.exclusive {
            return 0;
        }
        self.pump_rx();
        if !drain_idle_lookahead && !replica.has_client_outbox_pending() {
            return 0;
        }
        let mut drained = 0u32;
        if self.in_flight_count > 0 || !self.ready_steps.is_empty() {
            drained = self.drain_inflight_with_hooks(
                replica,
                gas.as_deref_mut(),
                prof,
                streaming.as_mut().map(|(s, gen)| (&mut **s, *gen)),
                on_step,
            );
        }
        if !replica.has_client_outbox_pending() {
            return drained;
        }
        let commands = replica.take_client_outbox();
        if commands.is_empty() {
            return drained;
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
                let patch_start = g.terrain_dirty.len();
                super::apply_terrain(replica, g, &unit_start);
                if let Some((s, gen)) = streaming.as_mut() {
                    s.observe(replica, *gen, &g.terrain_dirty[patch_start..]);
                }
            }
            self.recycle_frame(frame);
        }
        drained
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
            .reset_world_for_test(&mut replica, cfg, layout.clone(), &validator)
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
            scene.sim.matter.pulverized_visual.push(([12, 20, 10], 4));
            scene.sim.heat.burned_visual.push([13, 20, 10]);
            client.enter_exclusive(&mut scene);
            assert!(client.is_exclusive());
            assert_eq!(scene.sim.matter.pulverized_visual, vec![([12, 20, 10], 4)]);
            assert_eq!(scene.sim.heat.burned_visual, vec![[13, 20, 10]]);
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

        // Verify an ordinary pause (`drain_idle_lookahead == false`) with an EMPTY command
        // outbox keeps in-flight speculative lookahead buffered without blocking or advancing
        // `replica.tick`, then drains and fires all presentation hooks once forced or ordered!
        client.ensure_lookahead(&mut replica, profile::StepTraceMode::None);
        assert!(!replica.has_client_outbox_pending());
        let mut before_hooks = 0u32;
        let mut after_advanced_hooks = 0u32;
        let mut terrain_advanced_hooks = 0u32;
        let idle_paused_drained = client.drain_paused_outbox_with_hooks(
            &mut replica,
            None,
            None,
            None,
            false,
            |_, _, _| {
                before_hooks += 1;
            },
        );
        assert_eq!(
            idle_paused_drained, 0,
            "ordinary pause with empty outbox must keep idle lookahead buffered instead of advancing"
        );
        assert_eq!(before_hooks, 0);
        assert_eq!(replica.tick, 2);

        let drained = client.drain_paused_outbox_with_hooks(
            &mut replica,
            None,
            None,
            None,
            true,
            |phase, _, _| match phase {
                DrainedStepPhase::BeforeAdvanced => before_hooks += 1,
                DrainedStepPhase::AfterApply { advanced } => {
                    after_advanced_hooks += u32::from(advanced);
                }
                DrainedStepPhase::AfterTerrain { advanced } => {
                    terrain_advanced_hooks += u32::from(advanced);
                }
            },
        );
        direct.step();
        assert_eq!(drained, 1);
        assert_eq!(before_hooks, 1);
        assert_eq!(after_advanced_hooks, 1);
        assert_eq!(terrain_advanced_hooks, 1);
        assert_eq!(replica.tick, 3);
        assert_eq!(
            client.authoritative_state_hash(&replica),
            direct.state_hash()
        );
    }

    #[test]
    fn checkout_preserves_scheduled_ingress_and_rejected_reset_applies_inflight_frame() {
        let mut direct = small_arena();
        let _ = direct.execute_battle_lifecycle(BattleLifecycle::Autonomy { enabled: true });
        direct.start_battle().unwrap();

        let initial_replica = direct.fork_for_worker().unwrap();
        let worker_copy = direct.fork_for_worker().unwrap();
        let workshop = super::super::Workshop::new(initial_replica.layout.clone(), false);
        let mut app = super::super::panel::hud::tests::app_with_scene(initial_replica, workshop);
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.set_replica_mode(true);
            scene.sim.enable_client_outbox(true);
        }
        let mut client = SimWorkerClient::spawn(worker_copy, 0);

        // Queue a Move order into the client outbox, enter exclusive mode without stepping,
        // and immediately check back in: the scheduled command and sequence watermark must
        // survive checkout -> checkin and execute on the next worker step!
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            assert!(scene.sim.battle_order(0, Order::Move, Some([305, 315])));
            client.enter_exclusive(&mut scene);
            assert!(client.is_exclusive());
            // Not prematurely executed before stepping!
            assert_ne!(scene.sim.battle.actors[0].order, Order::Move);
            client.leave_exclusive(&mut scene);
            assert!(!client.is_exclusive());
            let mut done = client.step_blocking(&mut scene.sim, profile::StepTraceMode::None);
            assert!(done.advanced);
            scene.sim.apply_published_frame(&mut done.frame);
            client.recycle_frame(done.frame);
        }
        assert!(direct.battle_order(0, Order::Move, Some([305, 315])));
        direct.step();
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            assert_eq!(scene.sim.tick, 1);
            assert_eq!(scene.sim.battle.actors[0].order, Order::Move);
            assert_eq!(
                client.authoritative_state_hash(&scene.sim),
                direct.state_hash()
            );

            // Launch lookahead (1 -> 2), then trigger a rejected reset_world (invalid layout size):
            // replica must have drained & applied the in-flight step so tick == 2 and state_hash agrees!
            client.ensure_lookahead(&mut scene.sim, profile::StepTraceMode::None);
            let mut bad_layout = scene.sim.layout.clone().unwrap();
            bad_layout.size = [0, 0, 0];
            let validator = Validator::default();
            let cfg = scene.sim.config;
            assert!(client
                .reset_world_for_test(&mut scene.sim, cfg, Some(bad_layout), &validator)
                .is_err());
            direct.step();
            assert_eq!(scene.sim.tick, 2);
            assert_eq!(
                client.authoritative_state_hash(&scene.sim),
                direct.state_hash()
            );

            // Stress 8,193 commands across Checkout -> 1 exclusive step -> Checkin -> worker steps:
            // verifies (a) deferred command #8,193 never overtakes the 4,096 commands at T+1, and
            // (b) Checkin restores `unacked` receipt IDs so all 8,192 slots retire without stalling!
            for i in 0..8_193usize {
                let dest = if i == 8_192 {
                    [318, 328]
                } else if i >= 4_096 {
                    [312, 322]
                } else {
                    [306, 316]
                };
                assert!(scene.sim.battle_order(0, Order::Move, Some(dest)));
            }
            client.enter_exclusive(&mut scene);
            let gen = scene.generation;
            client.before_exclusive_step(&mut scene.sim, gen);
            // Only the first 4,096 commands (dest [306, 316]) may execute at tick 2;
            // command #8,193 ([318, 328]) must NOT overtake the T+1 batch!
            assert_eq!(scene.sim.units[0].motion.destination, Some([306, 316]));
            scene.sim.step();
            client.after_exclusive_step(&mut scene.sim, gen);
            client.leave_exclusive(&mut scene);

            // Step tick 3 (executes T+1 batch -> [312, 322]) and tick 4 (executes #8,193 -> [318, 328])
            // AND queue another 8,192 commands afterwards to prove zero receipt leaks!
            let mut d3 = client.step_blocking(&mut scene.sim, profile::StepTraceMode::None);
            assert!(d3.advanced);
            scene.sim.apply_published_frame(&mut d3.frame);
            client.recycle_frame(d3.frame);
            assert_eq!(scene.sim.units[0].motion.destination, Some([312, 322]));

            let mut d4 = client.step_blocking(&mut scene.sim, profile::StepTraceMode::None);
            assert!(d4.advanced);
            scene.sim.apply_published_frame(&mut d4.frame);
            client.recycle_frame(d4.frame);
            assert_eq!(scene.sim.units[0].motion.destination, Some([318, 328]));

            for _ in 0..4_096 {
                assert!(scene.sim.battle_order(0, Order::Hold, None));
            }
            let mut d5 = client.step_blocking(&mut scene.sim, profile::StepTraceMode::None);
            assert!(d5.advanced, "worker must not stall on leaked checkin receipts");
            scene.sim.apply_published_frame(&mut d5.frame);
            client.recycle_frame(d5.frame);
            assert_eq!(scene.sim.battle.actors[0].order, Order::Hold);
        }
    }

    #[test]
    fn rejected_reset_preserves_standalone_impact_gas_frame_acc_and_runtime_log() {
        let mut layout = RangeLayout::from_ron(include_str!(
            "../../../../../data/range-cover.ron"
        ))
        .unwrap();
        layout.battle = false;
        layout.size = [640, 192, 640];
        layout.blocks.clear();
        layout.shields.clear();
        layout.course = None;
        layout.clear_min = [64, 64];
        layout.clear_max = [600, 600];
        layout.units.clear();
        layout.gun_point = false;
        layout.gun = [180, 20, 200];
        layout.target = [220, 16, 200];
        let mut cfg = crate::config(false, false);
        cfg.charge_ticks = 0;
        let mut direct = BlastRange::with_layout(cfg, layout).unwrap();
        direct.set_physics_workers(1);
        direct.set_navigation_workers(1);
        // Advance synchronously to the exact tick right before the flying shell impacts!
        for _ in 0..64 {
            let mut peek = direct.fork_for_worker().unwrap();
            peek.step();
            if peek.impact.is_some() {
                break;
            }
            direct.step();
        }
        assert!(direct.impact.is_none(), "pre-impact state must not have impacted yet");
        let pre_impact_tick = direct.tick;

        let initial_replica = direct.fork_for_worker().unwrap();
        let worker_copy = direct.fork_for_worker().unwrap();
        let workshop = crate::Workshop::new(initial_replica.layout.clone(), false);
        let mut app = crate::panel::hud::tests::app_with_scene(initial_replica, workshop);
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.set_replica_mode(true);
            scene.sim.enable_client_outbox(true);
            scene.realtime = true;
            scene.acc = 0.10;
            scene.frame = 5;
        }
        let mut client = SimWorkerClient::spawn(worker_copy, 0);
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            let mut prof = profile::Profile::default();
            prof.activate_trigger_for_test();
            let trace = prof.step_trace_mode(scene.generation);
            assert!(matches!(trace, profile::StepTraceMode::Phases { .. }));
            client.ensure_lookahead(&mut scene.sim, trace);
            let good_layout = scene.sim.layout.clone().unwrap();
            let mut bad_layout = good_layout.clone();
            bad_layout.size = [0, 0, 0];
            let validator = Validator::default();
            let mut gas = render::gas::GasInput::default();
            gas.params.origin.w = 5.0;
            gas.params.charge = bevy::prelude::Vec4::new(1.0, 1.0, 6.4, 0.0);
            let mut visual = crate::moving::Visual::default();
            let mut fire_fx = crate::fire::Effects::default();
            let mut stream = crate::streaming::Streaming::default();
            let (log_tx, log_rx) = std::sync::mpsc::channel::<String>();
            struct ChanWriter(std::sync::mpsc::Sender<String>);
            impl std::io::Write for ChanWriter {
                fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                    let _ = self.0.send(String::from_utf8_lossy(buf).into_owned());
                    Ok(buf.len())
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    Ok(())
                }
            }
            let mut rt_log = crate::RuntimeLog(
                crate::status_log::Log::with_writer(ChanWriter(log_tx)).unwrap(),
            );
            assert!(crate::drain_and_reset_world_with_worker(
                &mut scene,
                cfg,
                Some(bad_layout),
                &validator,
                Some(&mut client),
                &mut gas,
                &mut visual,
                &mut fire_fx,
                &mut prof,
                &mut stream,
                Some(&mut rt_log),
            )
            .is_err());
            direct.step();
            assert!(direct.impact.is_some());
            assert_eq!(scene.sim.tick, pre_impact_tick + 1);
            assert_eq!(scene.sim.impact, direct.impact);
            assert_eq!(scene.frame, 6, "rejected reset must advance scene.frame for drained ticks");
            let expected_acc = 0.10 - 1.0 / sim_core::TICKS_PER_SECOND as f32;
            assert!(
                (scene.acc - expected_acc).abs() < 1e-6,
                "rejected reset must subtract drained tick debt from scene.acc"
            );
            assert!(
                gas.atmosphere.active_region_count() >= 1,
                "rejected reset must preserve standalone impact gas emission from drained ticks"
            );
            let (sim_ticks_rejected, trigger_rows_rejected) =
                prof.take_frame_and_trigger_ticks_for_test();
            assert_eq!(sim_ticks_rejected, 1);
            assert_eq!(
                trigger_rows_rejected,
                vec![(scene.generation, pre_impact_tick + 1)],
                "rejected reset must replay drained CoreTick into the continuing generation's stall Trigger"
            );
            drop(rt_log);
            let mut logged = String::new();
            while let Ok(chunk) = log_rx.recv_timeout(std::time::Duration::from_secs(2)) {
                logged.push_str(&chunk);
            }
            assert!(
                logged.to_ascii_uppercase().contains("IMPACT"),
                "rejected reset must emit RuntimeLog Status::Impact for drained impact tick, got: {logged:?}"
            );
            assert_eq!(
                client.authoritative_state_hash(&scene.sim),
                direct.state_hash()
            );

            // Now launch another lookahead step under an active stall `Trigger` and perform a
            // same-frame scenario launch (`exclusive_needed = true` + ACCEPTED reset `0 -> 1`):
            // `drain_and_reset_world_with_worker` runs BEFORE `sync_exclusive_mode`, so discarded
            // pre-reset ticks NEVER enter `simulation_ticks` or the stall `Trigger`, while the
            // worker cleanly enters exclusive mode on generation 1 at tick 0!
            let mut prof_accepted = profile::Profile::default();
            prof_accepted.activate_trigger_for_test();
            let trace2 = prof_accepted.step_trace_mode(scene.generation);
            client.ensure_lookahead(&mut scene.sim, trace2);
            assert!(crate::drain_and_reset_world_with_worker(
                &mut scene,
                cfg,
                Some(good_layout),
                &validator,
                Some(&mut client),
                &mut gas,
                &mut visual,
                &mut fire_fx,
                &mut prof_accepted,
                &mut stream,
                None,
            )
            .is_ok());
            crate::sync_exclusive_mode(
                Some(&mut client),
                true,
                &mut scene,
                &mut gas,
                &mut visual,
                &mut fire_fx,
                &mut prof_accepted,
                &mut stream,
                None,
            );
            assert!(client.is_exclusive());
            assert_eq!(scene.generation, 1);
            assert_eq!(scene.sim.tick, 0);
            let (sim_ticks_accepted, trigger_rows_accepted) =
                prof_accepted.take_frame_and_trigger_ticks_for_test();
            assert_eq!(sim_ticks_accepted, 0);
            assert!(
                trigger_rows_accepted.is_empty(),
                "scenario launch (exclusive + accepted reset) must never leave pre-reset stall Trigger ticks on the new generation's frame row"
            );
        }
    }
}
