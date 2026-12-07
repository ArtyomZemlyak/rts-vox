//! Single-thread owner for bounded external range and battle orders. The physical kernel
//! and its AI phase are unchanged. This adapter has no mutable world accessor.
use super::{BattleLifecycle, Command, Outcome};
use crate::blast::{
    ai::{AiOrder, Decision},
    battle::Phase,
    BlastRange, SnapshotDecodeError, SnapshotLimits,
};
use modding::explosion::ExplosionConfig;

#[path = "range_runtime_reset.rs"]
mod reset;
pub use reset::{ResetError, RetiredCommand, RetiredIngress, RetiredPlan};

#[cfg(test)]
#[path = "range_ai_plan_delivery_tests.rs"]
mod plan_delivery_tests;

#[path = "range_command_checkpoint.rs"]
mod checkpoint;
pub use checkpoint::DecodeLimits;
/// Encode one command in the same versioned representation as checkpoints.
pub fn save_recorded_command(b: &mut fx::blob::Blob, command: Command) {
    checkpoint::save_recorded_command(b, command)
}
/// Decode one command and return the number of bytes consumed.
pub fn read_recorded_command(bytes: &[u8]) -> Option<(Command, usize)> {
    checkpoint::read_recorded_command(bytes)
}

#[path = "range_ai_frame.rs"]
mod ai_frame;
pub use ai_frame::AiFrame;
pub(crate) use ai_frame::{AiStep, TacticalOrders};

#[cfg(test)]
#[path = "range_command_checkpoint_tests.rs"]
mod checkpoint_tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Includes pending commands AND completed receipts awaiting acknowledgement.
    pub retained: usize,
    pub producers: usize,
    pub per_tick: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Envelope {
    /// Caller-issued initial generation; reset advances it without wrapping.
    pub epoch: u64,
    /// Dense producer ID in 0..Limits::producers; sequences start at zero.
    pub producer: usize,
    pub sequence: u64,
    pub requested_tick: u32,
    pub command: Command,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandId {
    pub epoch: u64,
    pub ordinal: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub id: CommandId,
    pub envelope: Envelope,
    pub assigned_tick: u32,
    /// None confirms scheduling, Some confirms execution, including rejection.
    pub outcome: Option<Outcome>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionError {
    Epoch,
    Producer,
    Sequence { expected: u64 },
    PastTick,
    Full,
    Exhausted,
    Plan(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanEnvelope {
    pub epoch: u64,
    pub producer: usize,
    pub sequence: u64,
    /// Must match the existing AI scheduler; plans are never shifted by the
    /// player command budget or split across ticks.
    pub decision_tick: u32,
    pub decisions: Vec<Decision>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlanAttempt {
    pub decision: Decision,
    pub outcome: Outcome,
    pub fallback: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanState {
    Delivered,
    Executed {
        tick: u32,
        attempts: Vec<PlanAttempt>,
    },
    Cancelled {
        tick: u32,
    },
    /// A successfully applied AI configuration discarded this pending plan.
    Reconfigured {
        tick: u32,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanReceipt {
    pub id: CommandId,
    pub envelope: PlanEnvelope,
    pub delivered_tick: u32,
    pub state: PlanState,
}

// Transient handoff from the AI phase to its owner. The authoritative result
// lives in Inbox after step; a pending checkpoint re-arms this bounded buffer.
pub(crate) struct PlanExecution {
    pub tick: Option<u32>,
    pub attempts: Vec<PlanAttempt>,
}
impl PlanExecution {
    fn new(decisions: usize) -> Result<Box<Self>, &'static str> {
        let mut attempts = Vec::new();
        attempts
            .try_reserve_exact(decisions.checked_mul(2).ok_or("plan size overflow")?)
            .map_err(|_| "plan result allocation failed")?;
        Ok(Box::new(Self {
            tick: None,
            attempts,
        }))
    }
}

#[derive(Clone)]
struct Inbox {
    epoch: u64,
    limits: Limits,
    next: Vec<u64>,
    next_id: u64,
    // Sorted by (assigned tick, acceptance ID); no future command blocks an
    // earlier due command. Acceptance order resolves ties at the same tick.
    entries: Vec<Receipt>,
    plans: Vec<PlanReceipt>,
}

/// Checkpoint retaining the world AND authoritative ingress. Its versioned
/// byte representation is separate from the physical world's save format.
/// Saving only world().snapshot() loses ingress.
#[derive(Clone)]
pub struct Checkpoint {
    world: Vec<u8>,
    inbox: Inbox,
    snapshot_limits: SnapshotLimits,
}

/// Retained scheduler state across an exclusive client checkout/checkin cycle
/// (`SimWorker`), preserving due/future `(assigned_tick, ordinal)` commands,
/// producer sequence watermarks, and pending external AI plans without mutating
/// the physical world prematurely at checkout time.
#[derive(Clone)]
pub struct CheckedOutIngress {
    inbox: Inbox,
}

impl CheckedOutIngress {
    pub fn epoch(&self) -> u64 {
        self.inbox.epoch
    }

    pub fn rebind_epoch(&mut self, next_epoch: u64) {
        self.inbox.epoch = next_epoch;
        for entry in &mut self.inbox.entries {
            entry.id.epoch = next_epoch;
            entry.envelope.epoch = next_epoch;
        }
        for plan in &mut self.inbox.plans {
            plan.id.epoch = next_epoch;
            plan.envelope.epoch = next_epoch;
        }
    }

    pub fn admit_deferred(
        &mut self,
        current_tick: u32,
        next_seq: &mut u64,
        pending: &mut std::collections::VecDeque<Command>,
    ) {
        while let Some(&command) = pending.front() {
            if self.inbox.entries.len() + self.inbox.plans.len() >= self.inbox.limits.retained {
                break;
            }
            let expected = self.inbox.next[0];
            if *next_seq < expected {
                *next_seq = expected;
            }
            let Some(next_sequence) = expected.checked_add(1) else {
                let _ = pending.pop_front();
                break;
            };
            let Some(next_id) = self.inbox.next_id.checked_add(1) else {
                let _ = pending.pop_front();
                break;
            };
            let mut assigned_tick = current_tick;
            let mut reserved = 0;
            let mut exhausted = false;
            for entry in &self.inbox.entries {
                if entry.outcome.is_some() || entry.assigned_tick < assigned_tick {
                    continue;
                }
                if entry.assigned_tick > assigned_tick {
                    break;
                }
                reserved += 1;
                if reserved == self.inbox.limits.per_tick {
                    match assigned_tick.checked_add(1) {
                        Some(t) => {
                            assigned_tick = t;
                            reserved = 0;
                        }
                        None => {
                            exhausted = true;
                            break;
                        }
                    }
                }
            }
            if exhausted || assigned_tick == u32::MAX {
                let _ = pending.pop_front();
                break;
            }
            let _ = pending.pop_front();
            let envelope = Envelope {
                epoch: self.inbox.epoch,
                producer: 0,
                sequence: expected,
                requested_tick: current_tick,
                command,
            };
            let receipt = Receipt {
                id: CommandId {
                    epoch: self.inbox.epoch,
                    ordinal: self.inbox.next_id,
                },
                envelope,
                assigned_tick,
                outcome: None,
            };
            let at = self.inbox.entries.partition_point(|entry| {
                (entry.assigned_tick, entry.id.ordinal) < (assigned_tick, receipt.id.ordinal)
            });
            self.inbox.entries.insert(at, receipt);
            self.inbox.next[0] = next_sequence;
            self.inbox.next_id = next_id;
            *next_seq = next_sequence;
        }
    }

    pub fn before_step_with_pending(
        &mut self,
        world: &mut BlastRange,
        expected_epoch: u64,
        next_seq: &mut u64,
        pending: &mut std::collections::VecDeque<Command>,
    ) {
        if self.inbox.epoch == expected_epoch && !pending.is_empty() {
            self.admit_deferred(world.tick, next_seq, pending);
        }
        self.before_step(world, expected_epoch);
    }

    pub fn after_step_with_pending(
        &mut self,
        world: &mut BlastRange,
        expected_epoch: u64,
        next_seq: &mut u64,
        pending: &mut std::collections::VecDeque<Command>,
    ) {
        self.after_step(world, expected_epoch);
        if self.inbox.epoch == expected_epoch && !pending.is_empty() {
            self.admit_deferred(world.tick, next_seq, pending);
        }
    }

    pub fn before_step(&mut self, world: &mut BlastRange, expected_epoch: u64) {
        if self.inbox.epoch != expected_epoch {
            self.inbox.entries.clear();
            self.inbox.plans.clear();
            return;
        }
        if world.battle.plan_execution.is_none() {
            if let Some(receipt) = self
                .inbox
                .plans
                .iter()
                .find(|receipt| receipt.state == PlanState::Delivered)
            {
                if world.battle.ai.pending.as_ref() == Some(&receipt.envelope.decisions) {
                    world.battle.plan_execution =
                        PlanExecution::new(receipt.envelope.decisions.len()).ok();
                } else {
                    self.inbox.plans.clear();
                }
            }
        }
        for entry in &mut self.inbox.entries {
            if entry.outcome.is_none() && entry.assigned_tick <= world.tick {
                let outcome = world.execute_command(entry.envelope.command);
                entry.outcome = Some(outcome);
                if matches!(entry.envelope.command, Command::ConfigureEnemyAi { .. })
                    && outcome == Outcome::Applied
                    && world.battle.plan_execution.take().is_some()
                {
                    if let Some(plan) = self
                        .inbox
                        .plans
                        .iter_mut()
                        .rev()
                        .find(|receipt| receipt.state == PlanState::Delivered)
                    {
                        plan.state = PlanState::Reconfigured { tick: world.tick };
                    }
                }
            }
        }
        self.inbox.entries.retain(|entry| entry.outcome.is_none());
        self.inbox
            .plans
            .retain(|receipt| receipt.state == PlanState::Delivered);
    }

    pub fn after_step(&mut self, world: &mut BlastRange, expected_epoch: u64) {
        if self.inbox.epoch != expected_epoch {
            self.inbox.entries.clear();
            self.inbox.plans.clear();
            return;
        }
        if world
            .battle
            .plan_execution
            .as_ref()
            .is_some_and(|execution| execution.tick.is_some())
        {
            let _ = world.battle.plan_execution.take();
            self.inbox
                .plans
                .retain(|receipt| receipt.state != PlanState::Delivered);
        } else if world.battle.phase != Phase::Fighting
            && world.battle.plan_execution.take().is_some()
        {
            self.inbox
                .plans
                .retain(|receipt| receipt.state != PlanState::Delivered);
        }
    }
}

pub struct CommandRuntime {
    world: BlastRange,
    inbox: Inbox,
}

impl CommandRuntime {
    /// Own a range, a prepared roster or an already started battle. Launch and control
    /// commands use the same bounded ingress; reset_world retires that ingress.
    /// Limits are explicit owner configuration, not scenario physics settings.
    pub fn new(world: BlastRange, epoch: u64, limits: Limits) -> Result<Self, &'static str> {
        if world.is_replica() {
            return Err("command runtime requires an authoritative world");
        }
        if world.battle_mode() && !matches!(world.battle.phase, Phase::Setup | Phase::Fighting) {
            return Err("command runtime needs a prepared or started battle");
        }
        Ok(Self {
            world,
            inbox: Inbox::empty(epoch, limits)?,
        })
    }
    pub fn epoch(&self) -> u64 {
        self.inbox.epoch
    }
    pub fn world(&self) -> &BlastRange {
        &self.world
    }
    /// Return the live world once the caller no longer needs command ingress.
    /// Preserve the runtime if it still owns any commands or receipts.
    pub fn try_into_world(self) -> Result<BlastRange, Box<Self>> {
        if self.retained() != 0 {
            return Err(Box::new(self));
        }
        Ok(self.world)
    }

    pub fn retained(&self) -> usize {
        self.inbox.entries.len() + self.inbox.plans.len()
    }
    /// Returns true when the current world tick already holds `Limits::per_tick`
    /// unexecuted commands, so any newly submitted command would canonically
    /// schedule at `>= world.tick + 1`.
    pub fn current_tick_saturated(&self) -> bool {
        let tick = self.world.tick;
        let due = self
            .inbox
            .entries
            .iter()
            .filter(|entry| entry.outcome.is_none() && entry.assigned_tick == tick)
            .count();
        due >= self.inbox.limits.per_tick
    }
    pub fn receipt(&self, id: CommandId) -> Option<Receipt> {
        self.inbox
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .copied()
    }
    /// Remove a completed receipt only after the consumer has received it.
    /// Producer watermarks survive acknowledgement, so retries cannot re-execute.
    pub fn acknowledge(&mut self, id: CommandId) -> Option<Receipt> {
        let at = self
            .inbox
            .entries
            .iter()
            .position(|entry| entry.id == id && entry.outcome.is_some())?;
        Some(self.inbox.entries.remove(at))
    }
    pub fn plan_receipt(&self, id: CommandId) -> Option<&PlanReceipt> {
        self.inbox.plans.iter().find(|receipt| receipt.id == id)
    }
    pub fn acknowledge_plan(&mut self, id: CommandId) -> Option<PlanReceipt> {
        let at = self
            .inbox
            .plans
            .iter()
            .position(|receipt| receipt.id == id && receipt.state != PlanState::Delivered)?;
        Some(self.inbox.plans.remove(at))
    }
    /// Deliver one whole enemy plan atomically through the legacy validator.
    /// Scheduling acceptance is distinct from per-actor execution/fallback.
    /// Sequences, IDs and retention capacity are shared with player commands.
    pub fn submit_plan(&mut self, mut envelope: PlanEnvelope) -> Result<CommandId, AdmissionError> {
        use AdmissionError as E;
        if envelope.epoch != self.inbox.epoch {
            return Err(E::Epoch);
        }
        let Some(&expected) = self.inbox.next.get(envelope.producer) else {
            return Err(E::Producer);
        };
        if envelope.sequence != expected {
            return Err(E::Sequence { expected });
        }
        if self.retained() == self.inbox.limits.retained {
            return Err(E::Full);
        }
        let next_sequence = expected.checked_add(1).ok_or(E::Exhausted)?;
        let next_id = self.inbox.next_id.checked_add(1).ok_or(E::Exhausted)?;
        if envelope.decisions.len() > self.world.units.len() {
            return Err(E::Plan("AI plan must cover every living enemy"));
        }
        // All storage is reserved before mutating controller.pending. Each
        // selected decision can produce at most one attempt and one fallback.
        let execution = PlanExecution::new(envelope.decisions.len()).map_err(E::Plan)?;
        // Do not retain caller-controlled spare Vec capacity. A tiny plan
        // backed by a huge allocation must not bypass the owner's memory bound.
        let mut retained = Vec::new();
        retained
            .try_reserve_exact(envelope.decisions.len())
            .map_err(|_| E::Plan("plan retention allocation failed"))?;
        retained.extend_from_slice(&envelope.decisions);
        envelope.decisions = retained;
        let mut pending = Vec::new();
        pending
            .try_reserve_exact(envelope.decisions.len())
            .map_err(|_| E::Plan("plan allocation failed"))?;
        pending.extend_from_slice(&envelope.decisions);
        self.world
            .submit_enemy_ai_plan(envelope.decision_tick, pending)
            .map_err(E::Plan)?;
        self.world.battle.plan_execution = Some(execution);
        let id = CommandId {
            epoch: self.inbox.epoch,
            ordinal: self.inbox.next_id,
        };
        let producer = envelope.producer;
        self.inbox.plans.push(PlanReceipt {
            id,
            envelope,
            delivered_tick: self.world.tick,
            state: PlanState::Delivered,
        });
        self.inbox.next[producer] = next_sequence;
        self.inbox.next_id = next_id;
        Ok(id)
    }
    /// Scheduling is distinct from gameplay validation at execution. Commands
    /// for dead actors/targets still produce a retained Rejected outcome.
    pub fn submit(&mut self, envelope: Envelope) -> Result<Receipt, AdmissionError> {
        use AdmissionError as E;
        let inbox = &mut self.inbox;
        if envelope.epoch != inbox.epoch {
            return Err(E::Epoch);
        }
        let Some(&expected) = inbox.next.get(envelope.producer) else {
            return Err(E::Producer);
        };
        if envelope.sequence != expected {
            return Err(E::Sequence { expected });
        }
        if envelope.requested_tick < self.world.tick {
            return Err(E::PastTick);
        }
        if inbox.entries.len() + inbox.plans.len() == inbox.limits.retained {
            return Err(E::Full);
        }
        let next_sequence = expected.checked_add(1).ok_or(E::Exhausted)?;
        let next_id = inbox.next_id.checked_add(1).ok_or(E::Exhausted)?;
        let mut assigned_tick = envelope.requested_tick;
        // One bounded pass over sorted reservations; no quadratic rescan of
        // a saturated sequence of ticks. Existing assignments never move.
        let mut reserved = 0;
        for entry in &inbox.entries {
            if entry.outcome.is_some() || entry.assigned_tick < assigned_tick {
                continue;
            }
            if entry.assigned_tick > assigned_tick {
                break;
            }
            reserved += 1;
            if reserved == inbox.limits.per_tick {
                assigned_tick = assigned_tick.checked_add(1).ok_or(E::Exhausted)?;
                reserved = 0;
            }
        }
        // The physical clock increments at the END of a step.
        if assigned_tick == u32::MAX {
            return Err(E::Exhausted);
        }
        let receipt = Receipt {
            id: CommandId {
                epoch: inbox.epoch,
                ordinal: inbox.next_id,
            },
            envelope,
            assigned_tick,
            outcome: None,
        };
        let at = inbox.entries.partition_point(|entry| {
            (entry.assigned_tick, entry.id.ordinal) < (assigned_tick, receipt.id.ordinal)
        });
        inbox.entries.insert(at, receipt);
        inbox.next[envelope.producer] = next_sequence;
        inbox.next_id = next_id;
        Ok(receipt)
    }
    /// Update runtime worker counts atomically without exposing `&mut BlastRange`.
    pub fn configure_workers(
        &mut self,
        physics: Option<usize>,
        navigation: Option<usize>,
    ) -> bool {
        if physics.is_some_and(|w| !(1..=8).contains(&w))
            || navigation.is_some_and(|w| !(1..=8).contains(&w))
        {
            return false;
        }
        if let Some(w) = physics {
            assert!(self.world.set_physics_workers(w));
        }
        if let Some(w) = navigation {
            assert!(self.world.set_navigation_workers(w));
        }
        true
    }
    /// Execute one paused/setup command directly between ticks when the inbox is
    /// empty and no external AI plan is pending, preserving all checkpoint and
    /// per-tick reservation invariants.
    pub fn execute_paused_command(&mut self, command: Command) -> Result<Outcome, &'static str> {
        if self.retained() != 0 || self.world.battle.plan_execution.is_some() {
            return Err("paused command requires an idle runtime inbox");
        }
        Ok(self.world.execute_command(command))
    }
    /// Extract the authoritative world for exclusive client handoff, executing
    /// any remaining scheduled commands in canonical `(assigned_tick, ordinal)`
    /// order so no accepted command is ever discarded.
    pub fn into_world_draining_commands(mut self) -> BlastRange {
        for entry in &mut self.inbox.entries {
            if entry.outcome.is_none() {
                let _ = self.world.execute_command(entry.envelope.command);
            }
        }
        self.world
    }

    /// Detach the authoritative world and preserved scheduler ingress for an
    /// exclusive client checkout without prematurely executing current-tick or
    /// future-tick scheduled commands.
    pub fn into_exclusive(mut self) -> (BlastRange, CheckedOutIngress) {
        self.inbox.entries.retain(|entry| entry.outcome.is_none());
        self.inbox
            .plans
            .retain(|receipt| receipt.state == PlanState::Delivered);
        let _ = self.world.battle.plan_execution.take();
        (self.world, CheckedOutIngress { inbox: self.inbox })
    }

    /// Reconstruct a `CommandRuntime` on exclusive checkin, preserving valid
    /// producer sequence watermarks, due/future commands, pending AI plans,
    /// and returning the retained receipt IDs so worker acknowledgements
    /// retire every restored entry cleanly.
    pub fn from_exclusive(
        mut world: BlastRange,
        epoch: u64,
        mut checked_out: CheckedOutIngress,
    ) -> Option<(Self, Vec<CommandId>)> {
        if world.is_replica()
            || (world.battle_mode()
                && !matches!(world.battle.phase, Phase::Setup | Phase::Fighting))
        {
            return None;
        }
        if checked_out.inbox.epoch != epoch {
            return Self::new(world, epoch, checked_out.inbox.limits)
                .ok()
                .map(|rt| (rt, Vec::new()));
        }
        for entry in &mut checked_out.inbox.entries {
            if entry.outcome.is_none() && entry.assigned_tick < world.tick {
                let _ = world.execute_command(entry.envelope.command);
                entry.outcome = Some(Outcome::Rejected);
            }
        }
        checked_out
            .inbox
            .entries
            .retain(|entry| entry.outcome.is_none());
        checked_out.inbox.plans.retain(|receipt| {
            receipt.state == PlanState::Delivered
                && world.battle_mode()
                && matches!(world.battle.phase, Phase::Setup | Phase::Fighting)
                && world.battle.ai.pending.as_ref() == Some(&receipt.envelope.decisions)
        });
        let unacked: Vec<CommandId> = checked_out
            .inbox
            .entries
            .iter()
            .map(|entry| entry.id)
            .chain(checked_out.inbox.plans.iter().map(|plan| plan.id))
            .collect();
        Self::restore_inbox(world, checked_out.inbox).map(|rt| (rt, unacked))
    }
    fn drain_due_commands(&mut self) -> usize {
        let mut executed = 0;
        for entry in &mut self.inbox.entries {
            if entry.outcome.is_none() && entry.assigned_tick == self.world.tick {
                entry.outcome = Some(self.world.execute_command(entry.envelope.command));
                executed += 1;
                if matches!(entry.envelope.command, Command::ConfigureEnemyAi { .. })
                    && entry.outcome == Some(Outcome::Applied)
                    && self.world.battle.plan_execution.take().is_some()
                {
                    // Finalize before AfterMotion: the new Rules decision is
                    // not execution of the previously delivered external plan.
                    self.inbox
                        .plans
                        .iter_mut()
                        .rev()
                        .find(|receipt| receipt.state == PlanState::Delivered)
                        .expect("owned pending AI plan")
                        .state = PlanState::Reconfigured {
                        tick: self.world.tick,
                    };
                }
            }
        }
        executed
    }
    fn finish_step_plans(&mut self) {
        if self
            .world
            .battle
            .plan_execution
            .as_ref()
            .is_some_and(|execution| execution.tick.is_some())
        {
            let execution = self.world.battle.plan_execution.take().unwrap();
            let receipt = self
                .inbox
                .plans
                .iter_mut()
                .rev()
                .find(|receipt| receipt.state == PlanState::Delivered)
                .unwrap();
            receipt.state = PlanState::Executed {
                tick: execution.tick.unwrap(),
                attempts: execution.attempts,
            };
        } else if self.world.battle.phase != Phase::Fighting
            && self.world.battle.plan_execution.take().is_some()
        {
            let receipt = self
                .inbox
                .plans
                .iter_mut()
                .rev()
                .find(|receipt| receipt.state == PlanState::Delivered)
                .unwrap();
            receipt.state = PlanState::Cancelled {
                tick: self.world.tick - 1,
            };
        }
    }
    /// Drain external orders before ANY tick work. AI still runs after motion.
    /// Admission reserves both the per-tick slot and its eventual receipt.
    pub fn step(&mut self) -> Result<(), &'static str> {
        if self.world.tick == u32::MAX {
            return Err("command runtime clock exhausted");
        }
        self.drain_due_commands();
        self.world.step();
        self.finish_step_plans();
        Ok(())
    }
    /// Observed step with phase and motion detail boundaries for stall capture.
    pub fn step_observed_detail(
        &mut self,
        completed: impl FnMut(&'static str) + Send,
        detail: impl FnMut(&'static str) + Send,
        unit_detail: impl FnMut(usize, &'static str) + Send,
    ) -> Result<(), &'static str> {
        if self.world.tick == u32::MAX {
            return Err("command runtime clock exhausted");
        }
        self.drain_due_commands();
        self.world
            .step_observed_detail(completed, detail, unit_detail);
        self.finish_step_plans();
        Ok(())
    }
    /// Observed step with all physics and navigation task boundaries for `--profile-core`.
    pub fn step_observed_all_tasks(
        &mut self,
        completed: impl FnMut(&'static str) + Send,
        detail: impl FnMut(&'static str) + Send,
        unit_detail: impl FnMut(usize, &'static str) + Send,
        task_detail: impl Fn(usize, &'static str) + Sync + Send,
        physics_detail: impl Fn(usize, &'static str) + Sync + Send,
    ) -> Result<(), &'static str> {
        if self.world.tick == u32::MAX {
            return Err("command runtime clock exhausted");
        }
        self.drain_due_commands();
        self.world.step_observed_all_tasks(
            completed,
            detail,
            unit_detail,
            task_detail,
            physics_detail,
        );
        self.finish_step_plans();
        Ok(())
    }
    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            world: self.world.snapshot(),
            inbox: self.inbox.clone(),
            snapshot_limits: SnapshotLimits::DEFAULT,
        }
    }
    pub fn restore(config: ExplosionConfig, checkpoint: Checkpoint) -> Option<Self> {
        Self::restore_checkpoint(config, checkpoint).ok()
    }

    pub fn restore_checkpoint(
        config: ExplosionConfig,
        checkpoint: Checkpoint,
    ) -> Result<Self, SnapshotDecodeError> {
        let world = BlastRange::restore_with_limits(config, &checkpoint.world, checkpoint.snapshot_limits)?;
        Self::restore_inbox(world, checkpoint.inbox).ok_or(SnapshotDecodeError::InvalidCheckpoint)
    }

    fn restore_inbox(mut world: BlastRange, mut inbox: Inbox) -> Option<Self> {
        inbox.valid_for(&world).then_some(())?;
        // Clone need not preserve spare Vec capacity. Reserve before use,
        // rather than allocating when a restored inbox accepts a command.
        inbox
            .entries
            .try_reserve_exact(inbox.limits.retained - inbox.entries.len())
            .ok()?;
        inbox
            .plans
            .try_reserve_exact(inbox.limits.retained - inbox.plans.len())
            .ok()?;
        if let Some(receipt) = inbox
            .plans
            .iter()
            .find(|receipt| receipt.state == PlanState::Delivered)
        {
            if world.battle.ai.pending.as_ref()? != &receipt.envelope.decisions {
                return None;
            }
            world.battle.plan_execution =
                Some(PlanExecution::new(receipt.envelope.decisions.len()).ok()?);
        }
        Some(Self { world, inbox })
    }
    /// Physical hash plus all future-affecting ingress and retained receipts.
    /// Diagnostic call; not used by scheduling or the normal tick path.
    pub fn state_hash(&self) -> u64 {
        use fx::blob::Blob;
        let mut b = Blob::new();
        b.u64(self.world.state_hash());
        checkpoint::save_inbox(&mut b, &self.inbox);
        b.v.into_iter().fold(0xcbf29ce484222325u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        })
    }
}

fn save_decision(b: &mut fx::blob::Blob, decision: Decision) {
    b.usize(decision.actor);
    match decision.order {
        AiOrder::Attack(target) => {
            b.u8(0);
            b.usize(target);
        }
        AiOrder::Move(at) => {
            b.u8(1);
            for x in at {
                b.i32(x);
            }
        }
        AiOrder::Hold => b.u8(2),
        AiOrder::Auto => b.u8(3),
    }
}

#[cfg(test)]
#[path = "range_ai_configuration_tests.rs"]
mod ai_configuration_tests;

#[cfg(test)]
#[path = "range_gun_command_tests.rs"]
mod gun_command_tests;
