use super::*;
use modding::battle_ai_ml::{BattleAiMode, Tuning, TGT_HID, TGT_IN, TGT_OUT};
use modding::laboratory::{experiments::Plan, sources::BattleAiProfile as Profile};
use sim_core::battle_ai_ml::trace::{ActorTrace, DecisionFrame, Reason, SideTrace, TargetScore};
use sim_core::blast::ai::AiOrder;
use sim_core::blast::battle::{commands::Outcome, Phase};
use std::{
    collections::{BTreeMap, VecDeque},
    fmt::Write as _,
    sync::Arc,
};

#[path = "battle_ai/map.rs"]
mod map;
pub(super) use map::{pick_actor, pick_replay_actor};
pub use map::{build as build_map, draw};
#[path = "battle_ai/comparison.rs"]
pub(super) mod comparison;
#[path = "battle_ai/inspector.rs"]
pub(super) mod inspector;
#[path = "battle_ai/transport.rs"]
pub(super) mod transport;

pub const CATEGORY: u8 = 10;
pub const TAB: u8 = 33;
pub const DECISIONS: u8 = 34;
pub const CAMERA_ZOOM: f32 = 1.45;
const JOURNAL_LIMIT: usize = 96;
pub(super) const CHANGE_INK: Color = Color::srgb(0.78, 0.95, 0.57);
const SIDES: [&str; 2] = ["А", "Б"];
pub(super) const COLORS: [Color; 2] = [Color::srgb(0.21, 0.88, 1.0), Color::srgb(1.0, 0.37, 0.45)];
pub(super) const INSPECTED: Color = Color::srgb(0.84, 0.72, 1.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    VictoryA,
    VictoryB,
    Draw,
    Limit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Checkpoint {
    end: End,
    tick: u32,
    alive: [usize; 2],
    hash: u64,
}

impl Checkpoint {
    fn new(sim: &BlastRange, end: End) -> Self {
        Self {
            end,
            tick: sim.tick,
            alive: sim.battle_counts(),
            hash: sim.state_hash(),
        }
    }

    pub fn caption(self) -> String {
        let status = match self.end {
            End::VictoryA => "Победа А",
            End::VictoryB => "Победа Б",
            End::Draw => "Ничья",
            End::Limit => "Лимит наблюдения",
        };
        format!(
            "{status} · тик {} · в строю А {} / Б {}",
            self.tick, self.alive[0], self.alive[1]
        )
    }
}

pub(super) enum TickStop {
    Result(Checkpoint),
    Decision(u32),
}

struct LoggedFrame {
    decision: DecisionFrame,
    units: BTreeMap<usize, Vec3>,
    waypoints: BTreeMap<usize, Vec3>,
    changes: Vec<TargetChange>,
}

struct TargetChange {
    actor: usize,
    from: usize,
    to: usize,
}

fn ordered_attack(trace: &ActorTrace) -> Option<(usize, Outcome)> {
    let external = trace.external.filter(|attempt| attempt.outcome.accepted());
    let outcome = external.map_or(trace.policy_outcome, |attempt| Some(attempt.outcome));
    if let (Some(AiOrder::Attack(id)), Some(outcome @ (Outcome::Applied | Outcome::Unchanged))) =
        (trace.accepted_order(), outcome)
    {
        Some((id, outcome))
    } else {
        None
    }
}

fn target_change(actor: &ActorTrace, prior: Option<&DecisionFrame>) -> Option<TargetChange> {
    let (to, Outcome::Applied) = ordered_attack(actor)? else {
        return None;
    };
    let from = actor.previous.or_else(|| {
        let prior = prior?;
        let actor = prior
            .allied
            .actors
            .iter()
            .chain(&prior.enemy.actors)
            .find(|trace| trace.actor == actor.actor)?;
        ordered_attack(actor).map(|(id, _)| id)
    })?;
    (from != to).then_some(TargetChange {
        actor: actor.actor,
        from,
        to,
    })
}

impl LoggedFrame {
    fn capture(sim: &BlastRange, decision: &DecisionFrame, prior: Option<&DecisionFrame>) -> Self {
        let mut frame = Self {
            decision: decision.clone(),
            units: BTreeMap::new(),
            waypoints: BTreeMap::new(),
            changes: Vec::new(),
        };
        for actor in decision.allied.actors.iter().chain(&decision.enemy.actors) {
            frame.changes.extend(target_change(actor, prior));
            let order = actor.accepted_order();
            let attacked = match order {
                Some(AiOrder::Attack(id)) => Some(id),
                _ => None,
            };
            for id in [Some(actor.actor), actor.ranked_target, attacked]
                .into_iter()
                .flatten()
                .chain(actor.candidates.iter().map(|c| c.target))
            {
                if let Some(point) = map::unit_point(sim, id) {
                    frame.units.insert(id, point);
                }
            }
            if let (Some(AiOrder::Move([x, z])), Some(unit)) = (order, sim.units.get(actor.actor)) {
                let y = unit.motion.pos[1].to_int_trunc();
                let y = sim_core::battle_ai_ml::ground_top_near(&sim.world, x, z, y);
                frame
                    .waypoints
                    .insert(actor.actor, Vec3::new(x as f32, y as f32 + 8.0, z as f32));
            }
        }
        frame
    }

    fn tick(&self) -> u32 {
        self.decision.tick
    }

    fn change(&self, actor: usize) -> Option<&TargetChange> {
        self.changes.iter().find(|change| change.actor == actor)
    }
}

pub struct State {
    profiles: [Profile; 2],
    active: Option<[Profile; 2]>,
    model: Tuning,
    model_label: String,
    journal: VecDeque<LoggedFrame>,
    history_tick: Option<u32>,
    window_result: Option<Checkpoint>,
    terminal: Option<Checkpoint>,
    step_to_decision: bool,
    pub overlay: bool,
    pub overview: bool,
    pub side: usize,
    actors: [Option<usize>; 2],
    inspected: Option<(usize, usize)>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            profiles: [
                Profile {
                    model: false,
                    ranking: true,
                    occlusion: true,
                },
                Profile {
                    model: true,
                    ranking: true,
                    occlusion: true,
                },
            ],
            active: None,
            model: Tuning::stock(),
            model_label: "Штатный пакет".into(),
            journal: VecDeque::new(),
            history_tick: None,
            window_result: None,
            terminal: None,
            step_to_decision: false,
            overlay: true,
            overview: false,
            side: 1,
            actors: [None; 2],
            inspected: None,
        }
    }
}

pub fn is_scenario(plan: &Plan) -> bool {
    plan.is_ai_comparison()
}

pub fn active(lab: &Laboratory) -> bool {
    lab.constructor.experiment.as_ref().is_some_and(is_scenario)
}

pub(super) fn read_checkpoint(path: &std::path::Path) -> Result<Tuning, String> {
    let source = std::fs::read_to_string(path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Tuning::from_ron(&source)
}

impl State {
    pub fn profiles(&self) -> [Profile; 2] {
        self.profiles
    }

    pub fn load_profiles(&mut self, profiles: [Profile; 2]) {
        self.profiles = profiles;
    }

    pub fn load_model_path(
        &mut self,
        path: &std::path::Path,
        label: String,
    ) -> Result<(), String> {
        self.install_model(read_checkpoint(path)?, label);
        Ok(())
    }

    pub(super) fn install_model(&mut self, model: Tuning, label: String) {
        self.model = model;
        self.model_label = label;
        self.reset();
    }

    pub fn model_label(&self) -> &str {
        &self.model_label
    }

    pub fn pending_profiles(&self) -> bool {
        self.active.is_some_and(|applied| applied != self.profiles)
    }

    pub fn archived(&self) -> bool {
        self.history_tick.is_some()
    }

    pub fn finished(&self) -> bool {
        self.terminal.is_some()
    }

    pub fn reset(&mut self) {
        self.active = None;
        self.journal.clear();
        self.history_tick = None;
        self.window_result = None;
        self.terminal = None;
        self.step_to_decision = false;
        self.actors = [None; 2];
        self.inspected = None;
    }

    fn tuning(&self, p: Profile) -> Tuning {
        let mut model = self.model.with_mode(if p.model {
            BattleAiMode::Hybrid
        } else {
            BattleAiMode::Rules
        });
        if !p.ranking {
            model.target_weight_milli = 0;
        }
        if !p.occlusion {
            model.los_block_penalty = 0;
        }
        model
    }

    pub fn prepare_run(&mut self, sim: &mut BlastRange) {
        let [a, b] = self.profiles.map(|p| Arc::new(self.tuning(p)));
        sim.set_battle_ai_ml_overrides(Some(a), Some(b));
        sim.enable_battle_ai_trace();
        self.active = Some(self.profiles);
        self.journal.clear();
    }

    pub fn record(&mut self, sim: &BlastRange) -> bool {
        if let Some(frame) = sim.battle_ai_trace() {
            if self
                .journal
                .back()
                .is_none_or(|last| last.tick() < frame.tick)
            {
                if self.journal.len() == JOURNAL_LIMIT {
                    self.journal.pop_front();
                }
                let prior = self.journal.back().map(|entry| &entry.decision);
                let entry = LoggedFrame::capture(sim, frame, prior);
                self.journal.push_back(entry);
                if let Some(tick) = &mut self.history_tick {
                    *tick = (*tick).max(self.journal[0].tick());
                }
                return true;
            }
        }
        false
    }

    pub fn step_to_decision(&mut self) {
        self.history_tick = None;
        self.step_to_decision = true;
    }

    pub fn cancel_step(&mut self) {
        self.step_to_decision = false;
    }

    pub fn result(&self) -> Option<Checkpoint> {
        self.terminal.or(self.window_result)
    }

    pub fn observe(&mut self, sim: &BlastRange, deadline: Option<u32>) -> Option<TickStop> {
        self.active?;
        let decided = self.record(sim);
        let terminal = match sim.battle.phase {
            Phase::Victory => Some(End::VictoryA),
            Phase::Defeat => Some(End::VictoryB),
            Phase::Draw => Some(End::Draw),
            Phase::Setup | Phase::Fighting => None,
        };
        if let Some(end) = terminal.filter(|_| self.terminal.is_none()) {
            let result = Checkpoint::new(sim, end);
            self.terminal = Some(result);
            self.window_result.get_or_insert(result);
            self.cancel_step();
            return Some(TickStop::Result(result));
        }
        if self.window_result.is_none() && deadline.is_some_and(|end| sim.tick >= end) {
            let result = Checkpoint::new(sim, End::Limit);
            self.window_result = Some(result);
            self.cancel_step();
            return Some(TickStop::Result(result));
        }
        if self.step_to_decision && decided {
            self.cancel_step();
            return Some(TickStop::Decision(self.journal.back().unwrap().tick()));
        }
        None
    }

    fn frame_index(&self) -> Option<usize> {
        let latest = self.journal.len().checked_sub(1)?;
        if let Some(tick) = self.history_tick {
            return Some(
                self.journal
                    .partition_point(|f| f.tick() < tick)
                    .min(latest),
            );
        }
        if self.terminal.is_some() {
            return self
                .journal
                .iter()
                .rposition(|frame| self.side_actors(&frame.decision).iter().any(has_direction))
                .or_else(|| {
                    self.journal
                        .iter()
                        .rposition(|frame| !self.side_actors(&frame.decision).is_empty())
                })
                .or(Some(latest));
        }
        Some(latest)
    }

    fn frame(&self) -> Option<&DecisionFrame> {
        Some(&self.journal[self.frame_index()?].decision)
    }

    fn side_actors<'a>(&self, frame: &'a DecisionFrame) -> &'a [ActorTrace] {
        &side_trace(frame, self.side).actors
    }

    fn open_actor(&mut self, side: usize, id: usize) {
        let Some(index) = self.frame_index() else {
            return;
        };
        let frame = &self.journal[index];
        if side >= SIDES.len()
            || !side_trace(&frame.decision, side)
                .actors
                .iter()
                .any(|actor| actor.actor == id)
        {
            return;
        }
        let tick = frame.tick();
        self.side = side;
        self.actors[side] = Some(id);
        self.overview = false;
        if self.frame_index() != Some(index) {
            self.history_tick = Some(tick);
        }
    }

    fn actor_id(&self, frame: &DecisionFrame) -> Option<usize> {
        let actors = self.side_actors(frame);
        self.actors[self.side]
            .filter(|id| actors.iter().any(|a| a.actor == *id))
            .or_else(|| actors.iter().find(|a| has_direction(a)).map(|a| a.actor))
            .or_else(|| actors.first().map(|a| a.actor))
    }

    fn focus<'a>(&self, frame: &'a DecisionFrame) -> Option<&'a ActorTrace> {
        let id = self.actor_id(frame)?;
        self.side_actors(frame).iter().find(|a| a.actor == id)
    }

    fn focused_actor(&self) -> Option<&ActorTrace> {
        self.focus(self.frame()?)
    }

    fn inspected_target(&self, actor: &ActorTrace) -> Option<usize> {
        let (actor_id, target) = self.inspected?;
        (actor_id == actor.actor && actor.candidates.iter().any(|c| c.target == target))
            .then_some(target)
    }

    pub(super) fn alternative_target(&self) -> Option<usize> {
        let actor = self.focused_actor()?;
        actor
            .candidates
            .iter()
            .find(|c| Some(c.target) != actor.ranked_target)
            .map(|c| c.target)
    }

    fn change_history(&mut self, delta: i8) {
        if delta == 0 {
            self.history_tick = None;
        } else if let Some(index) = self.frame_index() {
            let next = index
                .saturating_add_signed(isize::from(delta))
                .min(self.journal.len() - 1);
            self.seek(self.journal[next].tick());
        }
    }

    fn seek(&mut self, tick: u32) {
        let Some(index) = self.frame_index() else {
            return;
        };
        if let Some(id) = self.actor_id(&self.journal[index].decision) {
            self.actors[self.side] = Some(id);
        }
        self.history_tick = Some(tick);
    }

    fn marks_change(&self, frame: &LoggedFrame, actor: Option<usize>) -> bool {
        frame
            .changes
            .iter()
            .any(|change| self.overview || Some(change.actor) == actor)
    }

    fn change_tick(&self, direction: i8) -> Option<u32> {
        let index = self.frame_index()?;
        let actor = self.focused_actor().map(|actor| actor.actor);
        let tick = |frame: &LoggedFrame| self.marks_change(frame, actor).then(|| frame.tick());
        match direction {
            -1 => self.journal.iter().take(index).rev().find_map(tick),
            1 => self.journal.iter().skip(index + 1).find_map(tick),
            _ => None,
        }
    }

    pub fn enabled(&self, action: LabAction) -> bool {
        match action {
            LabAction::AiSetting(side, setting) => setting == 0 || self.profiles[side].model,
            LabAction::AiSave => !self.journal.is_empty(),
            LabAction::AiStepDecision => {
                self.active.is_some() && self.terminal.is_none() && !self.step_to_decision
            }
            LabAction::AiHistory(-1) => self.frame_index().is_some_and(|i| i > 0),
            LabAction::AiHistory(0) => self.archived(),
            LabAction::AiHistory(1) => self
                .frame_index()
                .is_some_and(|i| i + 1 < self.journal.len()),
            LabAction::AiChange(direction) => self.change_tick(direction).is_some(),
            LabAction::AiSeek(tick) => self
                .journal
                .binary_search_by_key(&tick, LoggedFrame::tick)
                .is_ok(),
            LabAction::AiNext => self.frame().is_some_and(|f| self.side_actors(f).len() > 1),
            LabAction::AiActor(side, id) => {
                side < SIDES.len()
                    && self.frame().is_some_and(|frame| {
                        side_trace(frame, side)
                            .actors
                            .iter()
                            .any(|actor| actor.actor == id)
                    })
            }
            LabAction::AiCandidate(target) => self
                .focused_actor()
                .is_some_and(|a| a.candidates.iter().any(|c| c.target == target)),
            LabAction::AiOverlay => self.frame().is_some(),
            LabAction::AiOverview => self.overview || self.frame().is_some(),
            _ => true,
        }
    }

    pub fn selected(&self, action: LabAction) -> bool {
        match action {
            LabAction::AiSetting(side, 0) => self.profiles[side].model,
            LabAction::AiSetting(side, 1) => {
                self.profiles[side].model && self.profiles[side].ranking
            }
            LabAction::AiSetting(side, 2) => {
                self.profiles[side].model && self.profiles[side].occlusion
            }
            LabAction::AiFocus(side) => self.side == side,
            LabAction::AiCandidate(target) => {
                self.focused_actor()
                    .and_then(|actor| self.inspected_target(actor))
                    == Some(target)
            }
            LabAction::AiOverlay => self.overlay,
            LabAction::AiOverview => self.overview,
            _ => false,
        }
    }

    pub fn action(&mut self, action: LabAction) {
        match action {
            LabAction::AiSetting(side, setting) => {
                let profile = &mut self.profiles[side];
                match setting {
                    0 => profile.model = !profile.model,
                    1 => profile.ranking = !profile.ranking,
                    2 => profile.occlusion = !profile.occlusion,
                    _ => {}
                }
            }
            LabAction::AiSwap => self.profiles.swap(0, 1),
            LabAction::AiFocus(side) => self.side = side,
            LabAction::AiActor(side, id) => self.open_actor(side, id),
            LabAction::AiNext => {
                if let Some(frame) = self.frame() {
                    let actors = self.side_actors(frame);
                    let current = self.actor_id(frame);
                    self.actors[self.side] = actors
                        .iter()
                        .skip_while(|a| Some(a.actor) != current)
                        .nth(1)
                        .or_else(|| actors.first())
                        .map(|a| a.actor);
                }
            }
            LabAction::AiCandidate(target) => {
                if let Some(actor) = self
                    .focused_actor()
                    .filter(|a| a.candidates.iter().any(|c| c.target == target))
                {
                    self.inspected = (self.inspected_target(actor) != Some(target))
                        .then_some((actor.actor, target));
                    self.overview = false;
                    self.overlay = true;
                }
            }
            LabAction::AiHistory(delta) => self.change_history(delta),
            LabAction::AiChange(direction) => {
                if let Some(tick) = self.change_tick(direction) {
                    self.seek(tick);
                }
            }
            LabAction::AiSeek(tick) => self.seek(tick),
            LabAction::AiOverlay => self.overlay = !self.overlay,
            LabAction::AiOverview => self.overview = !self.overview,
            _ => {}
        }
    }

    pub fn save(&self, sim: &BlastRange, plan: &Plan) -> Result<String, String> {
        self.save_to(sim, plan, std::path::Path::new("out/material-lab/ai"))
            .map(|path| format!("Журнал сохранён · {}", path.display()))
    }

    pub fn save_to(
        &self,
        sim: &BlastRange,
        plan: &Plan,
        dir: &std::path::Path,
    ) -> Result<std::path::PathBuf, String> {
        let Some(profiles) = self.active else {
            return Err("Сначала запустите бой".into());
        };
        if self.journal.is_empty() {
            return Err("ИИ ещё не принял первое решение".into());
        }
        let mut log = format!(
            "Сценарий\t{}\nТик экспорта\t{}\nХеш состояния\t{:016x}\nРешения в журнале\t{} · тики {}–{}\nМодель\tTargetHead v{} INT8 SCReLU {TGT_IN}→{TGT_HID}→{TGT_OUT}\nПакет\t{}\nПериод решений\t{} тиков\n",
            plan.name, sim.tick, sim.state_hash(), self.journal.len(), self.journal[0].tick(),
            self.journal.back().unwrap().tick(), self.model.version, self.model_label(),
            sim.enemy_ai_tuning().decision_ticks
        );
        if let Some(result) = self.window_result {
            let _ = writeln!(
                log,
                "Контрольный срез\t{}\tхеш={:016x}",
                result.caption(),
                result.hash
            );
        }
        if let Some(result) = self.terminal.filter(|r| Some(*r) != self.window_result) {
            let _ = writeln!(
                log,
                "Окончание боя\t{}\tхеш={:016x}",
                result.caption(),
                result.hash
            );
        }
        for (side, profile) in SIDES.into_iter().zip(profiles) {
            let tuning = self.tuning(profile);
            if !tuning.enabled || !profile.model {
                let _ = writeln!(log, "{side}\tRules\tмодель выключена");
                continue;
            }
            let _ = writeln!(
                log,
                "{side}\t{}\tвес={}‰\tштраф LOS={}\tпороги (дистанция, обход, укрытие)={}/{}/{}",
                tuning.effective_mode().as_str(),
                tuning.target_weight_milli,
                tuning.los_block_penalty,
                tuning.kite_threshold,
                tuning.flank_threshold,
                tuning.cover_threshold
            );
        }
        let hash = |bytes: &[u8]| {
            bytes.iter().fold(0xcbf29ce484222325u64, |hash, byte| {
                (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
            })
        };
        let pack_id = if self.model_label() == "Штатный пакет" {
            hash(include_bytes!("../../../../../../data/battle-ai-ml.ron"))
        } else {
            hash(self.model.to_ron_string()?.as_bytes())
        };
        let _ = writeln!(
            log,
            "Пакет FNV-1a\t{pack_id:016x}\nЛимит журнала\t{JOURNAL_LIMIT} решений"
        );
        let _ = writeln!(log, "Юнит\tСторона\tТип");
        for (id, unit) in sim.units.iter().enumerate() {
            let _ = writeln!(
                log,
                "#{}\t{}\t{}",
                id + 1,
                SIDES[usize::from(!sim.allied(id))],
                locomotion::unit_short_name(unit.kind)
            );
        }
        let _ = writeln!(
            log,
            "Порядок выходов INT8\tатака, дистанция, обход, укрытие"
        );
        let _ = writeln!(log, "Порядок входов INT8\tдистанция/дальность, досягаемость, прежняя цель, прямой луч, высота заслона, дуга, фокус союзников, союзники рядом, враги рядом, перевес сил, урон цели, потеря ног цели, вооружение цели, мобильность цели, ценность цели, ответный огонь, здоровье юнита, опоры юнита, дальнобойность юнита, перевес дальности, юнит под щитом, щит рядом, цель под щитом, угроза базе");
        for entry in &self.journal {
            let frame = &entry.decision;
            for (index, data) in [&frame.allied, &frame.enemy].into_iter().enumerate() {
                let side = SIDES[index];
                if index == 0 && !frame.allied_autonomous {
                    let _ = writeln!(log, "\nТик {}\t{side}\tуправление=ручное", frame.tick);
                    continue;
                }
                let _ = writeln!(
                    log,
                    "\nТик {}\t{side}\tприказов={}\tзаписано={}\tпар ML={}\tлучей={}\tвычислений={}",
                    frame.tick,
                    data.telemetry.decisions,
                    data.actors.len(),
                    data.telemetry.pairs_considered,
                    data.telemetry.los_probes,
                    data.telemetry.mlp_evals
                );
                for actor in &data.actors {
                    let _ = writeln!(
                        log,
                        "#{}\t{}\t{}\tрезультат={}\tвыбор={}\tпрежняя={}\tудержание={}\tоценено={}",
                        actor.actor + 1,
                        order_text(actor.order),
                        reason(actor.reason),
                        outcome_text(actor.policy_outcome),
                        target_id(actor.ranked_target),
                        target_id(actor.previous),
                        actor.retained,
                        actor.scored
                    );
                    if let Some(attempt) = actor.external {
                        let _ = writeln!(
                            log,
                            "  Внешний приказ\t{}\t{}",
                            order_text(attempt.order),
                            outcome_text(Some(attempt.outcome))
                        );
                    }
                    if let Some(change) = entry.change(actor.actor) {
                        let _ = writeln!(
                            log,
                            "  Смена цели\t#{} → #{}",
                            change.from + 1,
                            change.to + 1
                        );
                    }
                    for c in &actor.candidates {
                        let _ = write!(
                            log,
                            "  #{}\tцена={}\tв радиусе={}",
                            c.target + 1,
                            c.cost,
                            c.in_reach
                        );
                        if let Some(m) = c.model {
                            let _ = write!(log, "\tлуч={}\tдуга={}\tпрепятствие={}\tцена до ML={}\tΔ ML={:+}\tвыходы={:?}\tвходы={:?}",
                                m.los.los_clear, m.los.arc_clear, m.los.block_excess, c.cost - m.cost_delta, m.cost_delta, m.outputs, m.inputs);
                        }
                        log.push('\n');
                    }
                }
            }
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_millis();
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("battle-{stamp}.txt"));
        use std::io::Write;
        let mut file = std::fs::File::create_new(&path).map_err(|e| e.to_string())?;
        if let Err(error) = file.write_all(log.as_bytes()) {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(error.to_string());
        }
        Ok(path)
    }
}

fn has_direction(actor: &ActorTrace) -> bool {
    matches!(
        actor.accepted_order(),
        Some(AiOrder::Attack(_) | AiOrder::Move(_))
    )
}

fn target_id(id: Option<usize>) -> String {
    id.map_or_else(|| "—".into(), |id| format!("#{}", id + 1))
}

fn order_text(order: AiOrder) -> String {
    match order {
        AiOrder::Attack(id) => format!("Атака #{}", id + 1),
        AiOrder::Move([x, z]) => format!("Движение к {x}, {z}"),
        AiOrder::Hold => "Удерживать позицию".into(),
        AiOrder::Auto => "Автоогонь".into(),
    }
}

fn outcome_text(outcome: Option<Outcome>) -> &'static str {
    match outcome {
        Some(Outcome::Applied) => "применён",
        Some(Outcome::Unchanged) => "прежний приказ",
        Some(Outcome::Queued) => "в очереди",
        Some(Outcome::Rejected) => "отклонён",
        Some(Outcome::PathFailed) => "маршрут не найден",
        Some(Outcome::Busy) => "исполнитель занят",
        None => "пропущен",
    }
}

pub(super) fn reason(reason: Reason) -> &'static str {
    match reason {
        Reason::Ranked => "ранжирование",
        Reason::Emplacement => "цели в радиусе орудия",
        Reason::Guard => "охрана базы",
        Reason::Siege => "осадный приоритет",
        Reason::Kite => "держать дистанцию",
        Reason::Flank => "обход преграды",
        Reason::Cover => "отход в укрытие",
    }
}

fn side_trace(frame: &DecisionFrame, side: usize) -> &SideTrace {
    if side == 0 {
        &frame.allied
    } else {
        &frame.enemy
    }
}

pub(super) fn unit_name(sim: &BlastRange, id: usize) -> String {
    sim.units.get(id).map_or_else(
        || target_id(Some(id)),
        |u| format!("#{} {}", id + 1, locomotion::unit_short_name(u.kind)),
    )
}

fn sight(sim: &BlastRange, actor: usize, c: &TargetScore) -> &'static str {
    if let Some(model) = c.model {
        if model.los.los_clear {
            return "открыт";
        }
        if model.los.arc_clear && sim.units.get(actor).is_some_and(|u| u.kind.artillery()) {
            return "дуга";
        }
        return "закрыт";
    }
    "—"
}

pub fn summary(lab: &Laboratory, sim: &BlastRange) -> String {
    let state = &lab.battle_ai;
    let profiles = state.active.unwrap_or(state.profiles);
    let name = |p: Profile| {
        if p.model {
            "TargetHead"
        } else {
            "Правила"
        }
    };
    let counts = sim
        .units
        .iter()
        .enumerate()
        .filter(|(_, u)| u.status.alive)
        .fold([0; 2], |mut counts, (i, _)| {
            counts[usize::from(!sim.allied(i))] += 1;
            counts
        });
    let mut out = format!(
        "А · {} / {} в строю\nБ · {} / {} в строю\nПакет · {}",
        if sim.battle.phase != Phase::Setup && !sim.battle.autonomous {
            "Ручное управление"
        } else {
            name(profiles[0])
        },
        counts[0],
        name(profiles[1]),
        counts[1],
        state.model_label()
    );
    if state.active.is_some_and(|p| p != state.profiles) {
        out.push_str("\nНовые параметры вступят в силу с F5.");
    }
    if lab.training_battle_follow.is_some() {
        out.push_str("\nСлежение · новый лидер лиги перезапустит этот бой.");
    }
    if let Some(result) = state.result() {
        let _ = write!(out, "\n{}", result.caption());
    }
    out
}

fn side_unit(sim: &BlastRange, id: usize) -> String {
    format!(
        "{} {}",
        SIDES[usize::from(!sim.allied(id))],
        unit_name(sim, id)
    )
}

pub fn timeline(lab: &Laboratory) -> String {
    let state = &lab.battle_ai;
    let Some(index) = state.frame_index() else {
        return "Журнал решений пока пуст".into();
    };
    let frame = &state.journal[index];
    let prefix = if state.archived() {
        "Архив"
    } else if state.terminal.is_some() {
        "Последнее действие"
    } else {
        "Журнал"
    };
    format!(
        "{prefix} · решение {}/{} · тик {}",
        index + 1,
        state.journal.len(),
        frame.tick()
    )
}

pub(super) fn play_caption(lab: &Laboratory, paused: bool) -> &'static str {
    if lab.battle_ai.finished() {
        "Бой завершён"
    } else if lab.shots == 0 {
        "Пуск"
    } else if paused {
        "Продолжить"
    } else {
        "Пауза"
    }
}

pub(super) fn team_caption(lab: &Laboratory, sim: &BlastRange, side: usize) -> String {
    let state = &lab.battle_ai;
    let profile = state.active.unwrap_or(state.profiles)[side];
    let mode = if side == 0 && sim.battle.phase != Phase::Setup && !sim.battle.autonomous {
        "Игрок"
    } else if lab.shots > 0 && state.active.is_none() {
        "Штатный ИИ"
    } else if profile.model {
        "ML"
    } else {
        "Правила"
    };
    let alive = sim.battle_counts()[side];
    format!("{} · {alive} · {mode}", SIDES[side])
}

pub(super) fn legend(lab: &Laboratory) -> String {
    let state = &lab.battle_ai;
    let Some(frame) = state.frame() else {
        return String::new();
    };
    let line = if state.overview {
        "Голубой · А   Коралловый · Б   Янтарный · манёвр"
    } else if state
        .focus(frame)
        .and_then(|actor| state.inspected_target(actor))
        .is_some()
    {
        "Стрелка · приказ   Сиреневый · цель на разборе"
    } else {
        "Стрелка · приказ   Пунктир · варианты   Янтарный · манёвр"
    };
    if state.archived() || state.terminal.is_some() {
        format!(
            "{line}\nМетки и стрелки с тика {} · поле в текущем состоянии",
            frame.tick
        )
    } else {
        format!("{line}\nНажмите на юнит на поле, чтобы увидеть его решение")
    }
}

fn command(sim: &BlastRange, order: AiOrder, reason: Reason) -> String {
    match order {
        AiOrder::Attack(id) => format!("Атаковать {}", side_unit(sim, id)),
        AiOrder::Move(_) => match reason {
            Reason::Guard => "Вернуться на пост",
            Reason::Kite => "Держать дистанцию",
            Reason::Flank => "Обойти препятствие",
            Reason::Cover => "Уйти в укрытие",
            _ => "Двигаться к точке",
        }
        .into(),
        AiOrder::Auto => "Огонь по целям в зоне".into(),
        AiOrder::Hold => "Держать позицию".into(),
    }
}

pub fn headline(lab: &Laboratory, sim: &BlastRange) -> String {
    let state = &lab.battle_ai;
    let side = SIDES[state.side];
    if lab.replay.position.is_some() {
        return "Выйдите из реплея, чтобы открыть журнал ИИ.".into();
    }
    let Some(frame) = state.frame() else {
        return match (lab.shots, state.active.is_some()) {
            (0, _) => "«До решения» запустит бой и поставит паузу после первого приказа ИИ.",
            (_, true) => "Ожидание первого приказа ИИ.",
            (_, false) => "Для этого прогона журнал решений недоступен.",
        }
        .into();
    };
    let Some(actor) = state.focus(frame) else {
        return if state.side == 0 && !frame.allied_autonomous {
            "Стороной А управляет игрок".into()
        } else {
            format!("Сторона {side} · на этом тике без приказов")
        };
    };
    let profile = state.active.unwrap_or(state.profiles)[state.side];
    let external = actor.external.filter(|a| a.outcome.accepted());
    let mode = match (external.is_some(), profile.model) {
        (true, _) => "План сценария",
        (false, true) => "ИИ + ML",
        (false, false) => "ИИ по правилам",
    };
    let (order, reason, outcome) = external
        .map_or((actor.order, actor.reason, actor.policy_outcome), |a| {
            (a.order, Reason::Ranked, Some(a.outcome))
        });
    let order = command(sim, order, reason);
    let action = match outcome {
        Some(Outcome::Applied | Outcome::Unchanged) => order,
        _ => format!("{order} · {}", outcome_text(outcome)),
    };
    format!("{} · {mode}\n{action}", side_unit(sim, actor.actor))
}

pub fn detail(lab: &Laboratory, sim: &BlastRange) -> String {
    let state = &lab.battle_ai;
    let Some(index) = state
        .frame_index()
        .filter(|_| lab.replay.position.is_none())
    else {
        return String::new();
    };
    let frame = &state.journal[index].decision;
    let Some(actor) = state.focus(frame) else {
        return if state.enabled(LabAction::AiHistory(-1)) {
            "Откройте предыдущий тик или выберите другую сторону.".into()
        } else {
            "Переключите сторону или дождитесь следующего решения.".into()
        };
    };
    let mut out = if actor.external.is_some_and(|a| a.outcome.accepted()) {
        format!(
            "Приказ из сценария. Предложение ИИ · {}.",
            order_text(actor.order)
        )
    } else {
        selection_reason(sim, actor)
    };
    if let Some(change) = state.journal[index].change(actor.actor) {
        let _ = write!(
            out,
            "\nСмена цели с #{} на #{}",
            change.from + 1,
            change.to + 1
        );
    }
    out
}

fn selection_reason(sim: &BlastRange, actor: &ActorTrace) -> String {
    let chosen = actor
        .candidates
        .iter()
        .find(|c| Some(c.target) == actor.ranked_target);
    let why = match actor.reason {
        Reason::Ranked if actor.retained => "Сохранил прежнюю цель. Выгода от смены слишком мала.",
        Reason::Ranked if chosen.is_some_and(|c| actor.candidates.first() == Some(c)) => {
            "Лучшая оценка среди целей."
        }
        Reason::Ranked if actor.ranked_target.is_none() => "ИИ не выбрал цель на этом тике.",
        Reason::Ranked => "ИИ выбрал цель по тактической оценке.",
        Reason::Emplacement => "Стационарное орудие ищет цель в зоне огня.",
        Reason::Guard => "Юнит назначен охранять базу.",
        Reason::Siege => "Осадная роль меняет приоритет баз и ближайших угроз.",
        Reason::Kite => "ИИ ищет позицию, с которой проще держать врага на расстоянии.",
        Reason::Flank => "Цель закрыта. ИИ ищет позицию для стрельбы в обход.",
        Reason::Cover => "ИИ нашёл укрытие для юнита под угрозой.",
    };
    let mut out = why.to_owned();
    if let Some(chosen) = chosen {
        if chosen.in_reach && chosen.model.is_some() {
            match sight(sim, actor.actor, chosen) {
                "открыт" => out.push_str(" Открыта для огня."),
                "дуга" => out.push_str(" Доступен выстрел по дуге."),
                _ => {}
            }
        }
        if let Some(model) = chosen.model.filter(|m| m.cost_delta != 0) {
            let effect = if model.cost_delta < 0 {
                "улучшила"
            } else {
                "ухудшила"
            };
            let _ = write!(
                out,
                " Модель {effect} оценку на {}.",
                model.cost_delta.abs()
            );
        }
    }
    out
}

pub fn model_info(lab: &Laboratory, sim: &BlastRange) -> String {
    let mut out = format!(
        "TargetHead v{} · INT8 SCReLU · {}-{}-{}\nРешение каждые {} тиков",
        lab.battle_ai.model.version,
        TGT_IN,
        TGT_HID,
        TGT_OUT,
        sim.enemy_ai_tuning().decision_ticks
    );
    let state = &lab.battle_ai;
    if let Some(frame) = state.frame().filter(|_| lab.replay.position.is_none()) {
        if let Some(actor) = state.focus(frame) {
            if let Some(c) = actor
                .candidates
                .iter()
                .find(|c| Some(c.target) == actor.ranked_target)
            {
                if let Some(m) = c.model {
                    let config = &state.model;
                    let _ = write!(out, "\n\n{} · цена {} + ({:+}) = {}\nВыход INT8 / порог\nДистанция {}/{} · Обход {}/{}\nУкрытие {}/{} · Атака {:+}",
                        target_id(Some(c.target)), c.cost - m.cost_delta, m.cost_delta, c.cost,
                        m.outputs[1], config.kite_threshold, m.outputs[2], config.flank_threshold,
                        m.outputs[3], config.cover_threshold, m.outputs[0]);
                }
            }
        }
        for (side, data) in SIDES.into_iter().zip([&frame.allied, &frame.enemy]) {
            let work = data.telemetry;
            let _ = write!(
                out,
                "\n{side} · {} приказов, {} прогонов сети, {} проб LOS",
                work.decisions, work.mlp_evals, work.los_probes
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_model_replaces_the_stock_pack_and_appears_in_the_summary() {
        let path = std::env::temp_dir().join(format!("rts-battle-preview-{}.ron", std::process::id()));
        let mut model = Tuning::stock();
        model.target_weight_milli = 777;
        std::fs::write(&path, model.to_ron_string().unwrap()).unwrap();
        let mut state = State::default();
        state
            .load_model_path(&path, "Прогон G7 · model.ron".into())
            .unwrap();
        assert_eq!(state.model_label(), "Прогон G7 · model.ron");
        assert_eq!(state.model.target_weight_milli, 777);
        assert_eq!(state.tuning(state.profiles[1]).target_weight_milli, 777);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn laboratory_battle_ai_candidate_rows_select_the_recorded_target() {
        use crate::laboratory::integration_tests::{app, click, enter};

        let mut app = app();
        enter(&mut app);
        let index = app
            .world()
            .resource::<Laboratory>()
            .experiments
            .iter()
            .position(|e| e.id == "ai-cover")
            .unwrap();
        click(&mut app, LabAction::Experiment(index));
        click(&mut app, LabAction::Fire);
        click(&mut app, LabAction::Pause);
        let advance = |app: &mut App, tick| {
            app.world_mut()
                .resource_scope(|world, mut lab: Mut<Laboratory>| {
                    let mut scene = world.resource_mut::<Scene>();
                    scene.sim.set_physics_workers(1);
                    scene.sim.set_navigation_workers(1);
                    while scene.sim.tick < tick {
                        assert!(tick_live(&mut lab, &mut scene));
                        scene.sim.step();
                        after_tick(&mut lab, &mut scene, 0);
                    }
                });
        };
        advance(&mut app, 1);
        let (slot, target, cost) = {
            let state = &app.world().resource::<Laboratory>().battle_ai;
            let actor = state.focused_actor().unwrap();
            let target = state.alternative_target().unwrap();
            let (index, candidate) = actor
                .candidates
                .iter()
                .enumerate()
                .find(|(_, c)| c.target == target)
                .unwrap();
            (index, target, candidate.cost)
        };
        app.add_systems(Update, inspector::sync.after(actions));
        let row = app
            .world_mut()
            .spawn((
                inspector::Row(slot),
                LabAction::AiCandidate(usize::MAX),
                Node::default(),
                Interaction::None,
            ))
            .id();
        let details = app
            .world_mut()
            .spawn((
                inspector::Readout::Details,
                Text::default(),
                TextColor::default(),
            ))
            .id();
        app.update();
        let action = LabAction::AiCandidate(target);
        assert!(*app.world().get::<LabAction>(row).unwrap() == action);
        let hash = app.world().resource::<Scene>().sim.state_hash();
        app.world_mut().entity_mut(row).insert(Interaction::Pressed);
        app.update();
        assert!(app
            .world()
            .resource::<Laboratory>()
            .battle_ai
            .selected(action));
        assert!(app
            .world()
            .get::<Text>(details)
            .unwrap()
            .0
            .contains(&format!("= {cost}")));
        assert_eq!(app.world().resource::<Scene>().sim.state_hash(), hash);
        advance(&mut app, 21);
        click(&mut app, LabAction::AiSeek(0));
        let sim = &app.world().resource::<Scene>().sim;
        assert_eq!(sim.tick, 21);
        let hash = sim.state_hash();
        let state = &app.world().resource::<Laboratory>().battle_ai;
        assert!(state.archived() && state.selected(action));
        let allied = state.frame().unwrap().allied.actors[1].actor;
        let enemy = state.frame().unwrap().enemy.actors[1].actor;
        click(&mut app, LabAction::AiOverview);
        app.add_systems(Update, comparison::sync.after(actions));
        let mut comparison_row = |side| {
            app.world_mut()
                .spawn((
                    comparison::Row { side, index: 1 },
                    LabAction::AiActor(side, usize::MAX),
                    Node::default(),
                    Interaction::None,
                ))
                .id()
        };
        let (left, right) = (comparison_row(0), comparison_row(1));
        let title = app
            .world_mut()
            .spawn((comparison::Readout::Title, Text::default()))
            .id();
        app.update();
        assert_eq!(
            app.world().get::<Text>(title).unwrap().0,
            "Приказы А и Б · тик 0"
        );
        assert!(*app.world().get::<LabAction>(left).unwrap() == LabAction::AiActor(0, allied));
        assert!(*app.world().get::<LabAction>(right).unwrap() == LabAction::AiActor(1, enemy));
        app.world_mut()
            .entity_mut(left)
            .insert(Interaction::Pressed);
        app.update();
        let state = &app.world().resource::<Laboratory>().battle_ai;
        assert!(!state.overview && !state.selected(action));
        assert_eq!(state.side, 0);
        assert_eq!(state.focused_actor().unwrap().actor, allied);
        assert_eq!(state.frame().unwrap().tick, 0);
        assert_eq!(app.world().resource::<Scene>().sim.state_hash(), hash);
    }

    #[test]
    fn laboratory_battle_ai_transport_starts_on_first_decision_and_scrubs_without_rewinding() {
        use crate::laboratory::integration_tests::{app, click, enter};
        use bevy::ui::RelativeCursorPosition;

        let mut app = app();
        enter(&mut app);
        let index = app
            .world()
            .resource::<Laboratory>()
            .experiments
            .iter()
            .position(|e| e.id == "ai-cover")
            .unwrap();
        click(&mut app, LabAction::Experiment(index));
        click(&mut app, LabAction::Tab(DECISIONS));
        click(&mut app, LabAction::AiStepDecision);

        let advance = |app: &mut App, expected_tick| {
            app.world_mut()
                .resource_scope(|world, mut lab: Mut<Laboratory>| {
                    let mut scene = world.resource_mut::<Scene>();
                    assert!(!scene.paused);
                    scene.sim.set_physics_workers(1);
                    scene.sim.set_navigation_workers(1);
                    while scene.sim.tick < expected_tick {
                        assert!(tick_live(&mut lab, &mut scene));
                        scene.sim.step();
                        if after_tick(&mut lab, &mut scene, 0) {
                            break;
                        }
                    }
                    assert!(scene.paused);
                    assert_eq!(scene.sim.tick, expected_tick);
                });
        };
        advance(&mut app, 1);
        assert_eq!(
            app.world()
                .resource::<Laboratory>()
                .battle_ai
                .frame()
                .unwrap()
                .tick,
            0
        );
        click(&mut app, LabAction::AiStepDecision);
        advance(&mut app, 21);
        click(&mut app, LabAction::AiPlay);
        let hash = app.world().resource::<Scene>().sim.state_hash();

        app.add_systems(Update, transport::update.after(actions));
        let track = app
            .world_mut()
            .spawn((
                transport::Track,
                Interaction::Pressed,
                RelativeCursorPosition {
                    cursor_over: true,
                    normalized: Some(Vec2::new(-0.5, 0.0)),
                },
            ))
            .id();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        app.update();
        {
            let state = &app.world().resource::<Laboratory>().battle_ai;
            assert!(state.archived());
            assert_eq!(state.frame().unwrap().tick, 0);
        }
        app.world_mut()
            .get_mut::<RelativeCursorPosition>(track)
            .unwrap()
            .normalized = Some(Vec2::new(0.5, 0.0));
        app.update();
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        let scene = app.world().resource::<Scene>();
        assert!(scene.paused);
        assert_eq!(scene.sim.tick, 21);
        assert_eq!(scene.sim.state_hash(), hash);
        let state = &app.world().resource::<Laboratory>().battle_ai;
        assert!(state.archived());
        assert_eq!(state.frame().unwrap().tick, 20);
        assert!(state.journal[0].changes.is_empty());
        assert_eq!(state.journal[1].changes.len(), 2);
        let switch = state.journal[1].change(3).unwrap();
        assert_eq!((switch.from, switch.to), (0, 1));
        let original = state.journal[1].decision.enemy.actors[0].clone();
        let prior = Some(&state.journal[0].decision);
        let mut lost_target = original.clone();
        lost_target.previous = None;
        assert_eq!(target_change(&lost_target, prior).unwrap().from, 0);
        lost_target.policy_outcome = Some(Outcome::Queued);
        assert!(target_change(&lost_target, prior).is_none());
        app.world_mut().spawn(Window {
            focused: false,
            ..default()
        });
        let handle = app
            .world_mut()
            .spawn((
                transport::Cursor::Handle,
                Node {
                    display: Display::None,
                    ..default()
                },
                BackgroundColor::default(),
            ))
            .id();
        let marker = app
            .world_mut()
            .spawn((
                transport::Cursor::Change(1),
                Node {
                    display: Display::None,
                    ..default()
                },
                BackgroundColor::default(),
            ))
            .id();
        app.update();
        assert_eq!(
            app.world().get::<Node>(handle).unwrap().display,
            Display::Flex
        );
        assert_eq!(app.world().get::<Node>(marker).unwrap().left, percent(100));
        assert_eq!(
            app.world().get::<Node>(marker).unwrap().display,
            Display::Flex
        );
        click(&mut app, LabAction::AiHistory(-1));
        let state = &app.world().resource::<Laboratory>().battle_ai;
        assert_eq!(state.change_tick(1), Some(20));
        click(&mut app, LabAction::AiFocus(0));
        assert_eq!(
            app.world().get::<Node>(marker).unwrap().display,
            Display::None
        );
        assert!(!app
            .world()
            .resource::<Laboratory>()
            .battle_ai
            .enabled(LabAction::AiChange(1)));
        click(&mut app, LabAction::AiOverview);
        assert_eq!(
            app.world().get::<Node>(marker).unwrap().display,
            Display::Flex
        );
        click(&mut app, LabAction::AiChange(1));
        let lab = app.world().resource::<Laboratory>();
        assert!(lab.battle_ai.archived());
        assert_eq!(lab.battle_ai.frame().unwrap().tick, 20);
        assert_eq!(app.world().resource::<Scene>().sim.state_hash(), hash);
        click(&mut app, LabAction::AiOverview);
        click(&mut app, LabAction::AiFocus(1));
        click(&mut app, LabAction::AiPlay);
        let state = &app.world().resource::<Laboratory>().battle_ai;
        assert!(!state.archived());
        assert_eq!(state.frame().unwrap().tick, 20);
        assert!(!app.world().resource::<Scene>().paused);
        click(&mut app, LabAction::AiStepDecision);
        advance(&mut app, 41);
        let hash = app.world().resource::<Scene>().sim.state_hash();
        click(&mut app, LabAction::AiChange(-1));
        let lab = app.world().resource::<Laboratory>();
        let sim = &app.world().resource::<Scene>().sim;
        assert_eq!(lab.battle_ai.frame().unwrap().tick, 20);
        assert!(detail(lab, sim).contains("Смена цели с #1 на #2"));
        assert_eq!(sim.state_hash(), hash);
    }

    fn wait_for_checkpoint(app: &mut App) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            app.update();
            let lab = app.world().resource::<Laboratory>();
            if lab.training_battle_load.is_none() {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "checkpoint loading timed out");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn laboratory_training_checkpoint_opens_a_real_multiunit_battle() {
        use crate::laboratory::integration_tests::{app, enter};
        let path = std::env::temp_dir().join(format!("rts-battle-scene-{}.ron", std::process::id()));
        std::fs::write(&path, Tuning::stock().to_ron_string().unwrap()).unwrap();
        let mut app = app();
        app.add_plugins(bevy::app::TaskPoolPlugin::default());
        enter(&mut app);
        app.world_mut()
            .resource_mut::<Laboratory>()
            .training_battle = Some(crate::laboratory::training::BattleRequest {
                run: std::path::PathBuf::from("integration-run"),
                weights: path.clone(),
                label: "Интеграционный чекпойнт".into(),
                follow: false,
            });
        wait_for_checkpoint(&mut app);
        let lab = app.world().resource::<Laboratory>();
        assert!(active(lab));
        assert_eq!(lab.battle_ai.model_label(), "Интеграционный чекпойнт");
        assert!(lab.battle_ai.active.is_some());
        let profiles = lab.battle_ai.active.unwrap();
        assert!(!profiles[0].model && profiles[1].model);
        let scene = app.world().resource::<Scene>();
        assert!(scene.sim.battle.autonomous);
        assert!(!scene.paused);
        assert_eq!(scene.sim.battle_counts(), [3, 3]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn stale_or_unreadable_training_checkpoint_keeps_the_current_scene() {
        use crate::laboratory::integration_tests::{app, enter};
        let mut app = app();
        app.add_plugins(bevy::app::TaskPoolPlugin::default());
        enter(&mut app);
        let before = app.world().resource::<Scene>().generation;
        let checkpoint = crate::laboratory::TrainingBattleLoad {
            generation: before,
            request: crate::laboratory::training::BattleRequest {
                run: std::path::PathBuf::new(),
                weights: std::path::PathBuf::new(),
                label: "Устаревший чекпойнт".into(),
                follow: false,
            },
            task: bevy::tasks::IoTaskPool::get().spawn(async { Ok(Tuning::stock()) }),
        };
        app.world_mut().resource_mut::<Laboratory>().training_battle_load = Some(checkpoint);
        app.world_mut().resource_mut::<Scene>().generation += 1;
        app.update();
        let lab = app.world().resource::<Laboratory>();
        assert!(lab.training_battle_load.is_none());
        assert_ne!(lab.battle_ai.model_label(), "Устаревший чекпойнт");
        assert_eq!(app.world().resource::<Scene>().generation, before + 1);

        let directory = std::env::temp_dir();
        app.world_mut().resource_mut::<Laboratory>().training_battle =
            Some(crate::laboratory::training::BattleRequest {
                run: directory.clone(),
                weights: directory.clone(),
                label: "Недоступный чекпойнт".into(),
                follow: false,
            });
        wait_for_checkpoint(&mut app);
        let lab = app.world().resource::<Laboratory>();
        assert!(lab.training_open);
        assert!(lab.notice.starts_with(directory.to_string_lossy().as_ref()));
        assert_ne!(lab.battle_ai.model_label(), "Недоступный чекпойнт");
        assert_eq!(app.world().resource::<Scene>().generation, before + 1);
    }

    #[test]
    fn laboratory_battle_ai_applies_independent_profiles_on_repeat() {
        use crate::laboratory::integration_tests::{app, click, enter};

        let mut app = app();
        enter(&mut app);
        let index = app
            .world()
            .resource::<Laboratory>()
            .experiments
            .iter()
            .position(|e| e.id == "ai-cover")
            .unwrap();
        click(&mut app, LabAction::Experiment(index));
        let poses = |sim: &BlastRange| sim.units.iter().map(|u| u.motion.pos).collect::<Vec<_>>();
        let start = poses(&app.world().resource::<Scene>().sim);
        assert_eq!(app.world().resource::<Laboratory>().ui.tab, TAB);
        click(&mut app, LabAction::AiSetting(1, 1));
        {
            let lab = app.world().resource::<Laboratory>();
            let sim = &app.world().resource::<Scene>().sim;
            let text = scene_file(lab, sim).unwrap().to_ron().unwrap();
            let file = modding::laboratory::catalog::SceneFile::from_ron(&text).unwrap();
            assert_eq!(
                file.workspace.battle_ai_profiles,
                Some(lab.battle_ai.profiles())
            );
        }
        click(&mut app, LabAction::Fire);
        click(&mut app, LabAction::Pause);

        let first_decision = |app: &mut App, swapped: bool| {
            app.world_mut()
                .resource_scope(|world, mut lab: Mut<Laboratory>| {
                    let mut scene = world.resource_mut::<Scene>();
                    scene.sim.set_physics_workers(1);
                    scene.sim.set_navigation_workers(1);
                    assert!(tick_live(&mut lab, &mut scene));
                    scene.sim.step();
                    assert!(!after_tick(&mut lab, &mut scene, 0));
                    let frame = scene.sim.battle_ai_trace().expect(&lab.notice);
                    let (rules, model) = if swapped {
                        (&frame.enemy, &frame.allied)
                    } else {
                        (&frame.allied, &frame.enemy)
                    };
                    assert_eq!(rules.telemetry.mlp_evals, 0);
                    assert!(model.telemetry.mlp_evals > 0);
                    assert!(model.actors[0]
                        .candidates
                        .iter()
                        .all(|c| c.model.unwrap().cost_delta == 0));
                    assert_eq!(lab.battle_ai.journal.len(), 1);
                    assert_eq!(lab.ui.tab, DECISIONS);
                });
        };
        first_decision(&mut app, false);
        click(&mut app, LabAction::Fire);
        {
            let lab = app.world().resource::<Laboratory>();
            assert!(lab.launch.is_empty());
            assert_eq!(lab.shots, 1);
            assert!(app.world().resource::<Scene>().paused);
            assert!(!ui::enabled(lab, LabAction::Fire));
        }
        let advance_decision = |app: &mut App| {
            app.world_mut()
                .resource_scope(|world, mut lab: Mut<Laboratory>| {
                    let mut scene = world.resource_mut::<Scene>();
                    for _ in 0..scene.sim.enemy_ai_tuning().decision_ticks {
                        assert!(tick_live(&mut lab, &mut scene));
                        scene.sim.step();
                        if after_tick(&mut lab, &mut scene, 0) {
                            break;
                        }
                    }
                });
        };
        click(&mut app, LabAction::AiStepDecision);
        assert!(!app.world().resource::<Scene>().paused);
        advance_decision(&mut app);
        assert!(app.world().resource::<Scene>().paused);
        assert_eq!(app.world().resource::<Scene>().sim.tick, 21);
        click(&mut app, LabAction::AiNext);
        let before = app.world().resource::<Scene>().sim.state_hash();
        let selection = |app: &App| {
            let state = &app.world().resource::<Laboratory>().battle_ai;
            let frame = state.frame().unwrap();
            (
                state.archived(),
                frame.tick,
                state.focus(frame).unwrap().actor,
            )
        };
        let (false, live_tick, actor) = selection(&app) else {
            panic!("live decision")
        };
        assert!(live_tick > 0);
        {
            let world = app.world();
            let lab = world.resource::<Laboratory>();
            let sim = &world.resource::<Scene>().sim;
            let title = headline(lab, sim);
            assert!(title.starts_with("Б #") && title.contains("ИИ + ML"));
            assert!(title.lines().nth(1).is_some());
        }
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ArrowLeft);
        app.update();
        assert_eq!(selection(&app), (true, 0, actor));
        assert_eq!(app.world().resource::<Scene>().sim.state_hash(), before);
        {
            let lab = app.world().resource::<Laboratory>();
            assert!(legend(lab).contains("с тика 0"));
            assert!(lab.battle_ai.enabled(LabAction::AiOverlay));
            assert!(lab.battle_ai.journal[0].units.contains_key(&actor));
        }
        advance_decision(&mut app);
        assert_eq!(selection(&app), (true, 0, actor));
        click(&mut app, LabAction::AiHistory(1));
        assert_eq!(selection(&app), (true, live_tick, actor));
        click(&mut app, LabAction::AiHistory(0));
        assert_eq!(selection(&app), (false, live_tick * 2, actor));
        app.world_mut()
            .resource_scope(|world, mut lab: Mut<Laboratory>| {
                use bevy::camera::{CameraProjection, RenderTargetInfo};

                let sim = &world.resource::<Scene>().sim;
                let state = &mut lab.battle_ai;
                let actor = state.frame().unwrap().allied.actors[0].actor;
                let point = map::unit_point(sim, actor).unwrap() - Vec3::Y * 12.0;
                let transform = GlobalTransform::from(
                    Transform::from_translation(point + Vec3::new(0.0, 130.0, 180.0))
                        .looking_at(point, Vec3::Y),
                );
                let projection = OrthographicProjection {
                    area: Rect::from_corners(Vec2::splat(-120.0), Vec2::splat(120.0)),
                    ..OrthographicProjection::default_3d()
                };
                let mut camera = Camera::default();
                camera.computed.clip_from_view = projection.get_clip_from_view();
                camera.computed.target_info = Some(RenderTargetInfo {
                    physical_size: UVec2::new(1920, 1080),
                    scale_factor: 1.0,
                });
                let cursor = camera.world_to_viewport(&transform, point).unwrap();
                assert_eq!(pick_replay_actor(sim, &camera, &transform, cursor), Some(actor));
                state.overview = true;
                pick_actor(state, sim, &camera, &transform, cursor);
                assert_eq!(state.side, 0);
                assert_eq!(state.focus(state.frame().unwrap()).unwrap().actor, actor);
                assert!(!state.overview);
            });
        click(&mut app, LabAction::AiSwap);
        assert!(
            app.world()
                .resource::<Scene>()
                .sim
                .battle_ai_trace()
                .unwrap()
                .enemy
                .telemetry
                .mlp_evals
                > 0
        );
        click(&mut app, LabAction::Repeat);
        assert_eq!(poses(&app.world().resource::<Scene>().sim), start);
        first_decision(&mut app, true);

        click(&mut app, LabAction::Repeat);
        let lab = app.world().resource::<Laboratory>();
        assert!(!lab.launch.is_empty());
        let suspended = lab.saved.as_ref().unwrap().scene.sim.state_hash();
        click(&mut app, LabAction::Back);
        app.world_mut()
            .resource_scope(|world, mut lab: Mut<Laboratory>| {
                let mut scene = world.resource_mut::<Scene>();
                assert!(lab.launch.is_empty());
                assert!(tick_live(&mut lab, &mut scene));
                assert!(!after_tick(&mut lab, &mut scene, 0));
                assert_eq!(scene.sim.state_hash(), suspended);
            });
    }

    #[test]
    fn laboratory_battle_ai_stock_scenarios_complete_and_repeat_is_deterministic() {
        let mut report = String::new();
        let mut run = |id: &str, swapped: bool| {
            let mut lab = Laboratory::new(false);
            let index = lab.experiments.iter().position(|e| e.id == id).unwrap();
            experiments::select(&mut lab, index).unwrap();
            if swapped {
                lab.battle_ai.action(LabAction::AiSwap);
            }
            let (mut sim, _) = lab.prepare().unwrap();
            sim.set_physics_workers(1);
            sim.set_navigation_workers(1);
            let plan = lab.constructor.experiment.as_ref().unwrap();
            lab.battle_ai.prepare_run(&mut sim);
            experiments::launch(plan, &mut sim).unwrap();
            lab.shots = 1;
            let mut combat_seen = false;
            let mut end = None;
            for _ in 0..plan.duration_ticks {
                sim.step();
                combat_seen |= !sim.battle.impacts.is_empty();
                if let Some(TickStop::Result(result)) =
                    lab.battle_ai.observe(&sim, Some(plan.duration_ticks))
                {
                    end = Some(result);
                    break;
                }
            }
            let result = end.expect("comparison must end or reach its exact limit");
            assert!(combat_seen, "{id}: no combat impacts");
            assert_eq!(result.tick, sim.tick);
            assert!(result.tick <= plan.duration_ticks);
            assert_eq!(
                result.end == End::Limit,
                sim.battle.phase == Phase::Fighting
            );
            if result.end == End::Limit {
                assert_eq!(result.tick, plan.duration_ticks);
            }
            let first = &lab.battle_ai.journal.front().unwrap().decision;
            assert_eq!(first.allied.telemetry.mlp_evals > 0, swapped);
            assert_eq!(first.enemy.telemetry.mlp_evals > 0, !swapped);
            assert_eq!(result.hash, sim.state_hash());
            if id == "ai-cover" && result.end == End::VictoryB {
                for action in [
                    LabAction::AiPlay,
                    LabAction::Pause,
                    LabAction::Step,
                    LabAction::AiStepDecision,
                ] {
                    assert!(!ui::enabled(&lab, action));
                }
                let state = &lab.battle_ai;
                let frame = state.frame().expect("last recorded decision");
                let actor = state
                    .focus(frame)
                    .expect("winning side still has a decision");
                assert!(has_direction(actor));
                assert!(frame.tick < result.tick);
                let snapshot = &state.journal[state.frame_index().unwrap()];
                assert!(snapshot.units.contains_key(&actor.actor));
                if let Some(AiOrder::Attack(target)) = actor.accepted_order() {
                    assert!(!sim.units[target].status.alive);
                    assert!(snapshot.units.contains_key(&target));
                }
                assert!(!headline(&lab, &sim).contains("без приказов"));
            }
            sim.step();
            lab.battle_ai.observe(&sim, None);
            assert_eq!(lab.battle_ai.window_result, Some(result));
            writeln!(
                report,
                "{id} swapped={swapped} ticks={} end={:?} alive={:?} hash={:016x}",
                result.tick, result.end, result.alive, result.hash
            )
            .unwrap();
            result
        };
        let cover = run("ai-cover", false);
        assert_eq!(cover, run("ai-cover", false));
        run("ai-cover", true);
        for experiment in modding::laboratory::experiments::stock() {
            if experiment.plan.is_ai_comparison() && experiment.id != "ai-cover" {
                run(&experiment.id, false);
            }
        }
        if let Some(path) = std::env::var_os("RTS_AI_BATTLE_AUDIT_OUT") {
            std::fs::write(path, report).unwrap();
        }
    }
}
