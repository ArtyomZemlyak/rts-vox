use super::*;

const SCREEN_CHECKPOINTS: [u32; 2] = [40, 80];
const SCREEN_FEATURES: usize = 6 * SCREEN_CHECKPOINTS.len();
const SCREEN_WIDTH: usize = INTERACTION_FEATURE_COUNT + SCREEN_FEATURES;
const MIN_GAIN: f64 = 12.0;

#[derive(Clone, Copy)]
enum Ranker<'a> {
    All,
    Fixed,
    Static(&'a [i32]),
    Short(u32),
    Learned(&'a [i32]),
}

#[derive(Clone, Copy)]
pub(super) struct EarlyStop {
    pub(super) min_gain: u32,
    pub(super) require_armed_lead: bool,
}

impl EarlyStop {
    fn allows(self, gain: f64, outcome: MatchOutcome) -> bool {
        gain >= f64::from(self.min_gain)
            && (!self.require_armed_lead || outcome.own_armed > outcome.opp_armed)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Settings<'a> {
    horizon: u32,
    limit: usize,
    ranker: Ranker<'a>,
    rounded_scores: bool,
    early_stop: Option<EarlyStop>,
    extension: Option<u32>,
}

impl Settings<'_> {
    pub(super) fn extends(self) -> bool {
        self.extension.is_some()
    }
}

#[derive(Default)]
pub(super) struct Work {
    baseline_ticks: u32,
    screen_ticks: u32,
    final_ticks: u32,
    screened: u32,
    finalists: u32,
    extended: u32,
}

impl Work {
    pub(super) fn as_array(&self) -> [u32; 5] {
        [self.baseline_ticks, self.screen_ticks, self.final_ticks, self.screened, self.finalists]
    }

    pub(super) fn extended(&self) -> u32 {
        self.extended
    }
}

pub(super) fn settings<'a>(
    horizon: Option<u32>,
    limit: Option<usize>,
    screen: Option<u32>,
    policies: &'a [Vec<i32>],
    weights: Option<&'a [i32]>,
    early_stop: Option<EarlyStop>,
    extension: Option<u32>,
) -> Option<Settings<'a>> {
    let Some(horizon) = horizon else {
        assert!(limit.is_none() && screen.is_none() && weights.is_none() && early_stop.is_none() && extension.is_none(),
                "forecast options need --forecast-ticks");
        return None;
    };
    assert!(early_stop.is_none_or(|stop| f64::from(stop.min_gain) >= MIN_GAIN),
            "forecast stop gain needs to cover the acceptance margin");
    assert!(extension.is_none_or(|long| long > horizon), "extended forecast horizon must exceed the initial horizon");
    let rounded_scores = limit.is_some() || screen.is_some() || early_stop.is_some() || extension.is_some();
    let explicit_limit = limit.is_some();
    let limit = limit.unwrap_or(2);
    assert!(horizon > 0 && limit > 0, "contact forecast needs a positive horizon and candidate limit");
    let ranker = if let Some(screen) = screen {
        assert!(screen > 0 && screen < horizon && policies.is_empty(), "early screening needs a shorter horizon and its own ranker");
        if let Some(weights) = weights {
            assert!(screen == SCREEN_CHECKPOINTS[1] && weights.len() == SCREEN_WIDTH
                    && weights.iter().all(|w| (-1_000_000..=1_000_000).contains(w)),
                    "learned screening needs 102 bounded coefficients and an 80-tick screen");
            Ranker::Learned(weights)
        } else {
            Ranker::Short(screen)
        }
    } else if limit == usize::MAX {
        assert!(weights.is_none() && policies.is_empty(), "the all-candidate forecast does not use a weight file");
        Ranker::All
    } else if explicit_limit && policies.is_empty() {
        assert!(weights.is_none(), "fixed-order forecasting does not use a weight file");
        Ranker::Fixed
    } else {
        assert!(weights.is_none() && policies.len() == 1, "static forecast screening needs one weight file");
        Ranker::Static(&policies[0])
    };
    Some(Settings { horizon, limit, ranker, rounded_scores, early_stop, extension })
}

fn round_metric(value: f64) -> f64 {
    (value * 1_000_000.0).round_ties_even() / 1_000_000.0
}

fn screen_features(estimate: MatchOutcome, baseline: MatchOutcome) -> [i64; 6] {
    [
        f64::from(estimate.win - baseline.win) / 2.0,
        f64::from(estimate.own_alive - estimate.opp_alive - baseline.own_alive + baseline.opp_alive) / 4.0,
        f64::from(estimate.own_armed - estimate.opp_armed - baseline.own_armed + baseline.opp_armed) / 4.0,
        round_metric(estimate.own_dmg_pct) - round_metric(baseline.own_dmg_pct),
        round_metric(estimate.opp_dmg_pct) - round_metric(baseline.opp_dmg_pct),
        round_metric(baseline.score) / 600.0,
    ].map(|value| (value.clamp(-1.0, 1.0) * CONTACT_FEATURE_SCALE as f64).round_ties_even() as i64)
}

fn learned_preview_score(
    world: &mut BlastRange,
    state: &RecordedDecision,
    plan: Plan,
    inputs: &context::Inputs,
    weights: &[i32],
    control: &[MatchOutcome; 2],
) -> i64 {
    let tick = state.frame.tick();
    let static_score = adaptive_contact_score(&state.features(plan, tick), inputs, &weights[..INTERACTION_FEATURE_COUNT], plan);
    let projected = SCREEN_CHECKPOINTS.into_iter().zip(*control).flat_map(|(offset, baseline)| {
        let end = tick.saturating_add(offset).min(state.end);
        screen_features(advance_contact_preview(world, end, state.allied), baseline)
    });
    static_score + projected.zip(&weights[INTERACTION_FEATURE_COUNT..])
        .map(|(input, &weight)| input * i64::from(weight)).sum::<i64>()
}

type ForecastChoice = (f64, Plan, BlastRange);

fn better_choice(gain: f64, plan: Plan, best: Option<(f64, Plan)>) -> bool {
    gain >= MIN_GAIN && best.is_none_or(|(previous, selected)| {
        gain > previous || (gain == previous && contact_key(plan) < contact_key(selected))
    })
}

fn rank_plans(plans: &[Plan], state: &RecordedDecision, ranker: Ranker<'_>, contexts: &context::ByAction) -> Vec<Plan> {
    let tick = state.frame.tick();
    let mut ranked: Vec<_> = plans.iter().map(|&plan| {
        let key = contact_key(plan);
        let score = match ranker {
            Ranker::Static(weights) => {
                let inputs = contexts.get(&key).unwrap_or(&[0; context::COUNT]);
                adaptive_contact_score(&state.features(plan, tick), inputs, weights, plan)
            }
            Ranker::Fixed => -((3 * (key[1] + key[2]) + [1, 0, 2][key[0]]) as i64),
            Ranker::All => 0,
            _ => unreachable!("static plan ranking cannot use a rollout"),
        };
        (Reverse(score), key, plan)
    }).collect();
    ranked.sort_unstable();
    ranked.into_iter().map(|(_, _, plan)| plan).collect()
}

pub(super) fn select(
    original: &mut BlastRange,
    origin: &impl Fn() -> BlastRange,
    state: &RecordedDecision,
    settings: Settings<'_>,
    contexts: &context::ByAction,
) -> (Option<(Plan, BlastRange)>, Work) {
    let mut work = Work::default();
    if matches!(settings.ranker, Ranker::Static(weights) if weights.iter().all(|&weight| weight == 0)) {
        return (None, work);
    }
    let plans = state.contact_options();
    if plans.is_empty() {
        return (None, work);
    }
    let tick = state.frame.tick();
    let at = |offset| tick.saturating_add(offset).min(state.end);
    let inputs = |plan| contexts.get(&contact_key(plan)).unwrap_or(&[0; context::COUNT]);
    let baseline_start = original.tick;
    let baseline = if matches!(settings.ranker, Ranker::Learned(_)) {
        Some(SCREEN_CHECKPOINTS.map(|offset| advance_contact_preview(original, at(offset), state.allied)))
    } else {
        None
    };
    let end = at(settings.horizon);
    let score = |value| if settings.rounded_scores { round_metric(value) } else { value };
    let control = score(advance_contact_preview(original, end, state.allied).score);
    work.baseline_ticks = original.tick - baseline_start;
    let extension = settings.extension.map(at).filter(|&long| long > end && both_sides_armed(original));
    let mut best: Option<ForecastChoice> = None;
    let mut uncertain = Vec::new();
    let mut consider = |plan, mut world: BlastRange| {
        let start = world.tick;
        let outcome = advance_contact_preview(&mut world, end, state.allied);
        let gain = score(outcome.score) - control;
        work.final_ticks += world.tick - start;
        work.finalists += 1;
        let improves = better_choice(gain, plan, best.as_ref().map(|&(gain, plan, _)| (gain, plan)));
        if improves {
            best = Some((gain, plan, world));
            uncertain.clear();
        } else if extension.is_some() && best.is_none() && (-MIN_GAIN..MIN_GAIN).contains(&gain)
            && both_sides_armed(&world)
        {
            uncertain.push((plan, world));
        }
        improves && settings.early_stop.is_some_and(|stop| stop.allows(gain, outcome))
    };
    match settings.ranker {
        Ranker::All | Ranker::Fixed | Ranker::Static(_) => {
            let ranked = rank_plans(&plans, state, settings.ranker, contexts);
            for (plan, world) in ranked.into_iter().filter_map(|plan| {
                apply_contact_plan(origin(), state, plan).map(|world| (plan, world))
            }).take(settings.limit) {
                if consider(plan, world) {
                    break;
                }
            }
        }
        Ranker::Short(_) | Ranker::Learned(_) => {
            let mut screened = Vec::new();
            for plan in plans {
                let Some(mut world) = apply_contact_plan(origin(), state, plan) else { continue; };
                let start = world.tick;
                let score = match settings.ranker {
                    Ranker::Short(offset) => (advance_contact_preview(&mut world, at(offset), state.allied).score
                                               * 1_000_000.0).round_ties_even() as i64,
                    Ranker::Learned(weights) => learned_preview_score(&mut world, state, plan, inputs(plan), weights,
                                                                       baseline.as_ref().expect("learned preview baseline")),
                    _ => unreachable!("early forecast needs a short or learned ranker"),
                };
                work.screen_ticks += world.tick - start;
                work.screened += 1;
                let key = (Reverse(score), contact_key(plan));
                let position = screened.partition_point(|(rank, _, _)| *rank < key);
                if position < settings.limit {
                    screened.insert(position, (key, plan, world));
                    if screened.len() > settings.limit {
                        screened.pop();
                    }
                }
            }
            for (_, plan, world) in screened {
                if consider(plan, world) {
                    break;
                }
            }
        }
    }
    if let Some(long) = extension.filter(|_| best.is_none() && !uncertain.is_empty()) {
        let start = original.tick;
        let control = score(advance_contact_preview(original, long, state.allied).score);
        work.baseline_ticks += original.tick - start;
        for (plan, mut world) in uncertain {
            let start = world.tick;
            let gain = score(advance_contact_preview(&mut world, long, state.allied).score) - control;
            work.final_ticks += world.tick - start;
            work.extended += 1;
            if better_choice(gain, plan, best.as_ref().map(|&(gain, plan, _)| (gain, plan))) {
                best = Some((gain, plan, world));
            }
        }
    }
    (best.map(|(_, plan, world)| (plan, world)), work)
}

struct CachedBranch {
    gain: f64,
    ticks: u32,
    stops_search: bool,
    world: Option<BlastRange>,
    outcome: Option<MatchOutcome>,
}

pub(super) fn select_batch(
    mut original: BlastRange,
    origin: &impl Fn() -> BlastRange,
    state: &RecordedDecision,
    settings: Settings<'_>,
    policies: &[Vec<i32>],
    contexts: &context::ByAction,
) -> Vec<(Option<Plan>, MatchOutcome, Work)> {
    let plans = state.contact_options();
    let start = original.tick;
    let end = state.frame.tick().saturating_add(settings.horizon).min(state.end);
    let score = |value| if settings.rounded_scores { round_metric(value) } else { value };
    let control = if !plans.is_empty() && policies.iter().any(|weights| weights.iter().any(|&w| w != 0)) {
        score(advance_contact_preview(&mut original, end, state.allied).score)
    } else {
        0.0
    };
    let baseline_ticks = original.tick - start;
    let mut original = Some(original);
    let mut baseline = None;
    let mut branches = BTreeMap::new();
    policies.iter().map(|weights| {
        let mut work = Work::default();
        let mut best = None;
        if !plans.is_empty() && weights.iter().any(|&w| w != 0) {
            work.baseline_ticks = baseline_ticks;
            let ranked = rank_plans(&plans, state, Ranker::Static(weights), contexts);
            for plan in ranked {
                let branch = branches.entry(plan).or_insert_with(|| {
                    let mut world = apply_contact_plan(origin(), state, plan)?;
                    let start = world.tick;
                    let preview = advance_contact_preview(&mut world, end, state.allied);
                    let gain = score(preview.score) - control;
                    let stops_search = settings.early_stop.is_some_and(|stop| stop.allows(gain, preview));
                    Some(CachedBranch { gain, ticks: world.tick - start, stops_search, world: Some(world), outcome: None })
                });
                let Some(branch) = branch else { continue; };
                work.final_ticks += branch.ticks;
                work.finalists += 1;
                let improves = better_choice(branch.gain, plan, best);
                if improves {
                    best = Some((branch.gain, plan));
                }
                if work.finalists as usize == settings.limit || (improves && branch.stops_search) {
                    break;
                }
            }
        }
        if let Some((_, plan)) = best {
            let branch = branches.get_mut(&plan).and_then(Option::as_mut).expect("chosen forecast branch");
            let outcome = *branch.outcome.get_or_insert_with(|| {
                finish_trial(branch.world.take().expect("unused forecast continuation"), state.end, state.allied)
            });
            (Some(plan), outcome, work)
        } else {
            let outcome = *baseline.get_or_insert_with(|| {
                finish_trial(original.take().expect("unused forecast control"), state.end, state.allied)
            });
            (None, outcome, work)
        }
    }).collect()
}
