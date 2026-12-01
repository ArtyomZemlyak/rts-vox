//! Bounded, read-only diagnostics from the tactical decision pass.
use super::{TacticalTelemetry, TerrainLos};
use crate::blast::ai::{AiOrder, Decision, UnitObservation};
use crate::blast::battle::commands::{Outcome, Producer};
use modding::battle_ai_ml::{TGT_IN, TGT_OUT};

const ACTORS_PER_SIDE: usize = 12;
const CANDIDATES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetScore {
    pub target: usize,
    pub cost: i64,
    /// Lower groups take precedence over cost within a tactical decision.
    pub priority_group: u8,
    pub in_reach: bool,
    pub model: Option<ModelScore>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelScore {
    pub los: TerrainLos,
    pub inputs: [i8; TGT_IN],
    pub outputs: [i8; TGT_OUT],
    /// Signed contribution to the final cost, in the same units.
    pub cost_delta: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Ranked,
    Emplacement,
    Guard,
    Siege,
    Kite,
    Flank,
    Cover,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrderAttempt {
    pub order: AiOrder,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActorTrace {
    pub actor: usize,
    pub previous: Option<usize>,
    pub candidates: Vec<TargetScore>,
    pub scored: usize,
    pub ranked_target: Option<usize>,
    pub retained: bool,
    pub reason: Reason,
    pub order: AiOrder,
    pub policy_outcome: Option<Outcome>,
    pub external: Option<OrderAttempt>,
    previous_score: Option<TargetScore>,
}

impl ActorTrace {
    pub(super) fn new(actor: &UnitObservation) -> Self {
        Self {
            actor: actor.id,
            previous: actor.ordered_target,
            candidates: Vec::with_capacity(CANDIDATES + 1),
            scored: 0,
            ranked_target: None,
            retained: false,
            reason: Reason::Ranked,
            order: AiOrder::Auto,
            policy_outcome: None,
            external: None,
            previous_score: None,
        }
    }

    pub(crate) fn score(&mut self, score: TargetScore) {
        if self.previous == Some(score.target) {
            if self.previous_score == Some(score) {
                return;
            }
            self.previous_score = Some(score);
        }
        self.scored += 1;
        let key = |c: &TargetScore| (c.priority_group, c.cost, c.target);
        let index = self.candidates.partition_point(|c| key(c) < key(&score));
        if index < CANDIDATES {
            self.candidates.insert(index, score);
            self.candidates.truncate(CANDIDATES);
        }
    }

    pub fn accepted_order(&self) -> Option<AiOrder> {
        if let Some(attempt) = self.external.filter(|a| a.outcome.accepted()) {
            return Some(attempt.order);
        }
        self.policy_outcome
            .filter(|outcome| outcome.accepted())
            .map(|_| self.order)
    }

    pub(super) fn finish(
        mut self,
        order: AiOrder,
        ranked_target: Option<usize>,
        reason: Reason,
    ) -> Self {
        self.order = order;
        self.reason = reason;
        self.ranked_target = ranked_target;
        self.retained = ranked_target.is_some()
            && ranked_target == self.previous
            && self
                .candidates
                .first()
                .is_some_and(|c| Some(c.target) != ranked_target);
        if let Some(previous) = self.previous_score.take() {
            if ranked_target == Some(previous.target)
                && !self.candidates.iter().any(|c| c.target == previous.target)
            {
                self.candidates.push(previous);
            }
        }
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SideTrace {
    pub actors: Vec<ActorTrace>,
    pub telemetry: TacticalTelemetry,
}

pub(crate) fn start(side: &Option<&mut SideTrace>, actor: &UnitObservation) -> Option<ActorTrace> {
    side.as_ref()
        .filter(|s| s.actors.len() < ACTORS_PER_SIDE)
        .map(|_| ActorTrace::new(actor))
}

pub(crate) fn finish(
    side: &mut Option<&mut SideTrace>,
    actor: Option<ActorTrace>,
    order: AiOrder,
    target: Option<usize>,
    reason: Reason,
) {
    if let (Some(side), Some(actor)) = (side, actor) {
        side.actors.push(actor.finish(order, target, reason));
    }
}

pub(crate) fn finish_order(
    side: &mut Option<&mut SideTrace>,
    actor: Option<ActorTrace>,
    order: AiOrder,
    reason: Reason,
) {
    let target = match order {
        AiOrder::Attack(target) => Some(target),
        _ => None,
    };
    finish(side, actor, order, target, reason);
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DecisionFrame {
    pub tick: u32,
    pub allied_autonomous: bool,
    pub allied: SideTrace,
    pub enemy: SideTrace,
}

impl DecisionFrame {
    pub(crate) fn acknowledge(
        &mut self,
        allied: bool,
        decision: Decision,
        producer: Producer,
        outcome: Outcome,
    ) {
        let side = if allied {
            &mut self.allied
        } else {
            &mut self.enemy
        };
        if let Some(actor) = side.actors.iter_mut().find(|a| a.actor == decision.actor) {
            if producer == Producer::EnemyPlan {
                actor.external = Some(OrderAttempt {
                    order: decision.order,
                    outcome,
                });
            } else {
                debug_assert_eq!(actor.order, decision.order);
                actor.policy_outcome = Some(outcome);
            }
        }
    }
}
