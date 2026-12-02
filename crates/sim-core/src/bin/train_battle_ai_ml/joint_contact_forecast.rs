use super::*;

const SCREEN_CHECKPOINTS: [u32; 2] = [40, 80];
const SCREEN_FEATURES: usize = 6 * SCREEN_CHECKPOINTS.len();
const SCREEN_WIDTH: usize = INTERACTION_FEATURE_COUNT + SCREEN_FEATURES;

#[derive(Clone, Copy)]
enum Ranker<'a> {
    All,
    Fixed,
    Static(&'a [i32]),
    Short(u32),
    Learned(&'a [i32]),
}

#[derive(Clone, Copy)]
pub(super) struct Settings<'a> {
    horizon: u32,
    limit: usize,
    ranker: Ranker<'a>,
    rounded_scores: bool,
}

pub(super) fn settings<'a>(
    horizon: Option<u32>,
    limit: Option<usize>,
    screen: Option<u32>,
    policies: &'a [Vec<i32>],
    weights: Option<&'a [i32]>,
) -> Option<Settings<'a>> {
    let Some(horizon) = horizon else {
        assert!(limit.is_none() && screen.is_none() && weights.is_none(), "forecast options need --forecast-ticks");
        return None;
    };
    let rounded_scores = limit.is_some() || screen.is_some();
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
    Some(Settings { horizon, limit, ranker, rounded_scores })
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

pub(super) fn select(
    original: &mut BlastRange,
    origin: &impl Fn() -> BlastRange,
    state: &RecordedDecision,
    settings: Settings<'_>,
    contexts: &context::ByAction,
) -> Option<(Plan, BlastRange)> {
    if matches!(settings.ranker, Ranker::Static(weights) if weights.iter().all(|&weight| weight == 0)) {
        return None;
    }
    let plans = state.contact_options();
    if plans.is_empty() {
        return None;
    }
    let tick = state.frame.tick();
    let at = |offset| tick.saturating_add(offset).min(state.end);
    let inputs = |plan| contexts.get(&contact_key(plan)).unwrap_or(&[0; context::COUNT]);
    let baseline = if matches!(settings.ranker, Ranker::Learned(_)) {
        Some(SCREEN_CHECKPOINTS.map(|offset| advance_contact_preview(original, at(offset), state.allied)))
    } else {
        None
    };
    let end = at(settings.horizon);
    let score = |value| if settings.rounded_scores { round_metric(value) } else { value };
    let control = score(advance_contact_preview(original, end, state.allied).score);
    let mut best: Option<(f64, Plan, BlastRange)> = None;
    let mut consider = |plan, mut world| {
        let gain = score(advance_contact_preview(&mut world, end, state.allied).score) - control;
        if gain >= 12.0 && best.as_ref().is_none_or(|(previous, selected, _)| {
            gain > *previous || (gain == *previous && contact_key(plan) < contact_key(*selected))
        }) {
            best = Some((gain, plan, world));
        }
    };
    match settings.ranker {
        Ranker::All | Ranker::Fixed | Ranker::Static(_) => {
            let mut ranked: Vec<_> = plans.into_iter().map(|plan| {
                let key = contact_key(plan);
                let score = match settings.ranker {
                    Ranker::Static(weights) => adaptive_contact_score(&state.features(plan, tick), inputs(plan), weights, plan),
                    Ranker::Fixed => -((3 * (key[1] + key[2]) + [1, 0, 2][key[0]]) as i64),
                    _ => 0,
                };
                (Reverse(score), key, plan)
            }).collect();
            ranked.sort_unstable();
            for (plan, world) in ranked.into_iter().filter_map(|(_, _, plan)| {
                apply_contact_plan(origin(), state, plan).map(|world| (plan, world))
            }).take(settings.limit) {
                consider(plan, world);
            }
        }
        Ranker::Short(_) | Ranker::Learned(_) => {
            let mut screened = Vec::new();
            for plan in plans {
                let Some(mut world) = apply_contact_plan(origin(), state, plan) else { continue; };
                let score = match settings.ranker {
                    Ranker::Short(offset) => (advance_contact_preview(&mut world, at(offset), state.allied).score
                                               * 1_000_000.0).round_ties_even() as i64,
                    Ranker::Learned(weights) => learned_preview_score(&mut world, state, plan, inputs(plan), weights,
                                                                       baseline.as_ref().expect("learned preview baseline")),
                    _ => unreachable!("early forecast needs a short or learned ranker"),
                };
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
                consider(plan, world);
            }
        }
    }
    best.map(|(_, plan, world)| (plan, world))
}
