use super::data::{OpeningReason, TacticalDecision};
use super::super::{battle_ai, Laboratory, Scene};
use sim_core::{
    battle_ai_ml::trace::{ActorTrace, Reason},
    blast::{ai::AiOrder, battle::Order, BlastRange},
};
use std::borrow::Cow;

pub(in super::super) const TACTIC_CHOICE_SLOTS: usize = 7;

pub(in super::super) struct TacticChoices<'a> {
    choices: &'a [TacticalDecision],
    start: u32,
    current: Option<usize>,
    first: usize,
}

impl TacticChoices<'_> {
    pub fn current_slot(&self) -> Option<usize> {
        self.current.map(|current| current - self.first)
    }

    pub fn slot(&self, slot: usize) -> Option<(usize, u32)> {
        if slot >= TACTIC_CHOICE_SLOTS {
            return None;
        }
        let index = self.first + slot;
        let &(tick, _, _) = self.choices.get(index)?;
        Some((index + 1, tick + 1))
    }

    pub fn label(&self, slot: usize) -> Option<String> {
        let (number, tick) = self.slot(slot)?;
        Some(format!("№{number} · тик {}", tick - self.start))
    }

    pub fn title(&self, live: bool) -> String {
        let label = if self.choices[0].2.is_some() { "Решения PPO" } else { "Решения модели на проверке" };
        if live {
            format!("{label} · переходы после записи")
        } else {
            format!("{label} · всего {}", self.choices.len())
        }
    }
}

pub(in super::super) fn tactic_choices(lab: &Laboratory) -> Option<TacticChoices<'_>> {
    let sample = lab.training_sample.as_ref()?;
    if sample.walking || sample.candidate_side.is_none() || !lab.training_watch.show_decisions
        || lab.training_watch.failed_playback || lab.training_replay_pending.is_some()
    {
        return None;
    }
    let (start, end) = lab.replay.bounds()?;
    let at = lab.replay.position?;
    lab.replay.tape.as_ref()?.tactics.as_ref()?;
    let choices = &sample.tactical_decisions;
    let first = choices.partition_point(|choice| choice.0 < start);
    let last = choices.partition_point(|choice| choice.0 < end);
    let choices = choices.get(first..last).filter(|choices| !choices.is_empty())?;
    let current = choices.partition_point(|choice| choice.0 < at).checked_sub(1);
    let first = current.unwrap_or(0) / TACTIC_CHOICE_SLOTS * TACTIC_CHOICE_SLOTS;
    Some(TacticChoices { choices, start, current, first })
}

pub(in super::super) fn installed(lab: &Laboratory, sim: &BlastRange) -> bool {
    lab.training_sample.as_ref().is_some_and(|sample| !sample.walking)
        && !lab.training_watch.failed_playback
        && lab.training_replay_pending.is_none()
        && lab.replay.position == Some(sim.tick)
}

pub(in super::super) struct Selection {
    pub id: usize,
    pub order: Order,
    pub aim: Option<usize>,
    pub destination: Option<[i32; 2]>,
    pub next: Option<[i32; 2]>,
}

impl Selection {
    pub fn target(&self) -> Option<usize> {
        self.aim.or(match self.order {
            Order::Attack(id) => Some(id),
            _ => None,
        })
    }
}

pub(in super::super) fn active(lab: &Laboratory, sim: &BlastRange) -> bool {
    lab.training_watch.has_battle && lab.training_watch.show_decisions && installed(lab, sim)
}

pub(in super::super) fn update_trace(lab: &mut Laboratory, scene: &mut Scene) {
    let active = active(lab, &scene.sim).then_some(scene.generation);
    let previous = lab.training_watch.review_trace;
    if active == previous {
        return;
    }
    if active.is_some() {
        scene.sim.enable_battle_ai_trace();
    } else if previous == Some(scene.generation) {
        scene.sim.disable_battle_ai_trace();
    }
    lab.training_watch.review_trace = active;
}

fn actor_id(lab: &Laboratory, sim: &BlastRange) -> Option<usize> {
    let status = &lab.training_watch;
    let side = lab.training_sample.as_ref()?.candidate_side;
    status.review_actor.or_else(|| {
        // Keep the initial focus on the same actor even if its machine is lost.
        (0..sim.units.len()).find(|&id| side.is_none_or(|side| sim.allied(id) == (side == 0)))
    })
}

pub(in super::super) fn selection(lab: &Laboratory, sim: &BlastRange) -> Option<Selection> {
    if !active(lab, sim) {
        return None;
    }
    let id = actor_id(lab, sim)?;
    let unit = sim.units.get(id).filter(|unit| unit.status.alive)?;
    let actor = sim.battle.actors.get(id)?;
    let destination = unit.motion.destination;
    let next = destination.and_then(|_| unit.motion.path.get(unit.motion.cursor).copied());
    Some(Selection { id, order: actor.order, aim: actor.target, destination, next })
}

fn accepted_trace<'a>(sim: &'a BlastRange, selected: &Selection) -> Option<&'a ActorTrace> {
    let frame = sim.battle_ai_trace()?;
    let side = if sim.allied(selected.id) { &frame.allied } else { &frame.enemy };
    let actor = side.actors.iter().find(|actor| actor.actor == selected.id)?;
    if actor.external.is_some_and(|attempt| attempt.outcome.accepted()) {
        return None;
    }
    let matches = match (actor.accepted_order()?, selected.order) {
        (AiOrder::Attack(a), Order::Attack(b)) => a == b,
        (AiOrder::Move(goal), Order::Move) => selected.destination == Some(goal),
        (AiOrder::Auto, Order::Auto) | (AiOrder::Hold, Order::Hold) => true,
        _ => false,
    };
    matches.then_some(actor)
}

pub(in super::super) fn caption(lab: &Laboratory, sim: &BlastRange) -> String {
    let tactics = tactic_caption(lab, sim);
    if !active(lab, sim) {
        return tactics.unwrap_or_default();
    }
    let mut caption = tactics.map(|text| format!("{text}\n")).unwrap_or_else(||
        lab.training_sample.as_ref().and_then(|sample| sample.opening_choice.as_ref())
        .map_or_else(String::new, |choice| {
            let reason = match choice.reason {
                OpeningReason::Model => "выбор модели",
                OpeningReason::Exploration => "пробный выбор при обучении",
                OpeningReason::Control => "контрольный бой",
                OpeningReason::Unknown => return String::new(),
            };
            format!("Тактика на старте · {} ({reason}) · Соперник — {}\n", choice.tactic, choice.opponent)
        }));
    let Some(id) = actor_id(lab, sim) else { return caption };
    if sim.units.get(id).is_none() {
        return format!("{caption}Машина #{} ещё вне боя · Выберите другую машину на поле", id + 1);
    }
    let name = battle_ai::unit_name(sim, id);
    let side = if sim.allied(id) { "Синие" } else { "Красные" };
    let Some(selected) = selection(lab, sim) else {
        return format!("{caption}{side} · {name} выбыл · Выберите другую машину на поле");
    };
    let order = match selected.order {
        Order::Attack(target) => format!("Атака {}", battle_ai::unit_name(sim, target)),
        Order::Move => "Манёвр".into(),
        Order::Hold => "Удержание позиции".into(),
        Order::Auto => "Автоматический огонь".into(),
        Order::Ground(_) => "Огонь по точке".into(),
        Order::Pilot { .. } => "Ручное управление".into(),
        Order::Rally(_) => "Точка сбора".into(),
        Order::Dig(_) => "Добыча".into(),
        Order::Reclaim(_) => "Сбор обломков".into(),
        Order::Build(_) => "Строительство".into(),
        Order::Repair(_) => "Ремонт".into(),
        Order::Support(_) => "Поддержка".into(),
    };
    caption.push_str(&format!("Приказ машины · {side} · {name} · {order}"));
    if let Some([x, z]) = selected.destination {
        caption.push_str(&format!(" · К точке {x}, {z}"));
    }
    if let Some(target) = selected.aim.filter(|id| selected.order != Order::Attack(*id)) {
        caption.push_str(&format!(" · Прицел {}", battle_ai::unit_name(sim, target)));
    }
    if let Some(actor) = accepted_trace(sim, &selected) {
        if actor.retained {
            caption.push_str(" · Сохранил прежнюю цель");
        } else if actor.reason != Reason::Ranked {
            caption.push_str(&format!(" · Причина — {}", battle_ai::reason(actor.reason)));
        } else if actor.scored > 0 {
            caption.push_str(&format!(" · Целей оценено {}", actor.scored));
        }
    }
    caption.push_str("   |   Стрелка — следующий участок пути · Пунктир — цель · Нажмите на машину");
    caption
}

pub(in super::super) fn tactic_caption(lab: &Laboratory, sim: &BlastRange) -> Option<String> {
    if !installed(lab, sim) {
        return None;
    }
    let tape = lab.replay.tape.as_ref()?;
    let tactics = tape.tactics.as_ref()?;
    let sample = lab.training_sample.as_ref()?;
    let title = |id: u32| {
        if id == 0 {
            return Cow::Borrowed("Обычные правила");
        }
        sample.tactic_titles.get(id as usize - 1).map(|pack| pack.title.trim())
            .filter(|title| !title.is_empty() && title.chars().count() <= 56 && !title.chars().any(char::is_control))
            .map(Cow::Borrowed).unwrap_or_else(|| Cow::Owned(format!("Модель {id}")))
    };
    let active_choices = tactics.choices_at(sim.tick);
    let [blue, red] = active_choices;
    let mut caption = format!("Тактика команд · Синие — {} · Красные — {}", title(blue), title(red));
    if lab.training_watch.show_decisions {
        let choice = tactic_choices(lab).and_then(|choices| {
            let index = choices.current?;
            Some((index, *choices.choices.get(index)?))
        });
        if let Some((side, (index, (tick, action, probability)))) = sample.candidate_side.zip(choice)
            .filter(|(side, (_, (_, action, _)))| active_choices.get(*side) == Some(action))
        {
            let team = if side == 0 { "Синие" } else { "Красные" };
            let tick = tick - tape.start + 1;
            let source = if probability.is_some() { "Выбор PPO" } else { "Выбор модели" };
            caption.push_str(&format!("\n{source} №{} · {team} · «{}»", index + 1, title(action)));
            if let Some(probability) = probability {
                caption.push_str(&format!(" · Шанс выбора {:.1}%", f64::from(probability) / 100.0));
            }
            caption.push_str(&format!(" · Тик {tick}"));
            return Some(caption);
        }
        let next = tactics.switches().partition_point(|switch| switch[0] < sim.tick);
        if let Some(switch) = next.checked_sub(1).and_then(|index| tactics.switches().get(index)) {
            let tick = switch[0].saturating_sub(tape.start) + 1;
            caption.push_str(&format!(" · Смена на тике {tick}"));
        }
    }
    Some(caption)
}
