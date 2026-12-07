use super::*;

const SCREEN_CHECKPOINTS: [u32; 2] = [40, 80];
const GAIN_SCALE: i64 = 1_000_000;
const GAIN_WIDTH: usize = 1 + 3 * 6;
const BREADTH_WIDTH: usize = 7;
const LEARNED_EXTEND_MARGIN: i64 = GAIN_SCALE * GAIN_SCALE / 50;
const LEARNED_EXTEND_ARMED: i32 = 6;
const SCREEN_FEATURES: usize = 6 * SCREEN_CHECKPOINTS.len();
const SCREEN_WIDTH: usize = INTERACTION_FEATURE_COUNT + SCREEN_FEATURES;
const MIN_GAIN: f64 = 12.0;
const CALIBRATION_WIDTH: usize = 1 + 3 * 7;
const CALIBRATION_SCALE: f64 = 10_000.0;
const CALIBRATION_MARGIN: f64 = 0.1;
const PAIR_SLOT_WIDTH: usize = 1 + 2 * INTERACTION_FEATURE_COUNT;
const SWAP_KINDS: [usize; 4] = [0, 1, 2, 4];
pub(super) const FIXED_SWAP_WIDTH: usize = 13 + 2 * INTERACTION_FEATURE_COUNT;
pub(super) const SLATE_WIDTH: usize = 2 + SWAP_KINDS.len() + 2 * INTERACTION_FEATURE_COUNT;
pub(super) const REPAIR_WIDTH: usize = 14 + 2 * INTERACTION_FEATURE_COUNT + 11;
const REPAIR_WEIGHT_SCALE: i64 = 10_000;
const REPAIR_MARGIN: i64 = 350;
pub(super) const CONFIRM_WIDTH: usize = 1 + SWAP_KINDS.len() + 2 * 14;
const CONFIRM_HORIZON: u32 = 480;
const CONFIRM_MARGIN: i64 = 400;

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
    pub(super) min_finalists: usize,
}

impl EarlyStop {
    fn allows(self, gain: f64, outcome: MatchOutcome) -> bool {
        gain >= f64::from(self.min_gain)
            && (!self.require_armed_lead || outcome.own_armed > outcome.opp_armed)
    }
}

#[derive(Clone, Copy)]
pub(super) enum PairSlot<'a> {
    Fixed,
    Learned(&'a [i32]),
}

impl PairSlot<'_> {
    fn uses_geometry(self) -> bool {
        matches!(self, Self::Learned(weights) if weights.len() == PAIR_SLOT_WIDTH + PAIR_GEOMETRY_FEATURE_COUNT)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Breadth<'a> {
    Trace,
    Confidence,
    Learned(&'a [i32]),
}

impl Breadth<'_> {
    fn widens(self, inputs: [i64; BREADTH_WIDTH]) -> bool {
        match self {
            Self::Trace => true,
            Self::Confidence => {
                let mut gains = [0, inputs[1], inputs[2]];
                gains.sort_unstable();
                inputs[3].min(inputs[4]) > 0 && gains[2] - gains[1] <= LEARNED_EXTEND_MARGIN / GAIN_SCALE
            }
            Self::Learned(weights) => inputs.into_iter().zip(weights)
                .map(|(input, &weight)| input * i64::from(weight)).sum::<i64>() > 0,
        }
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
    diversity: Option<u32>,
    calibration: Option<&'a [i32]>,
    learned_gain: Option<&'a [i32]>,
    breadth: Option<Breadth<'a>>,
    breadth_batch: bool,
    pair_slot: Option<PairSlot<'a>>,
    fixed_swap: bool,
    slate_prior: Option<&'a [i32]>,
    anchored_slate: Option<usize>,
    fill_slate_pair: Option<usize>,
    slate_repairs: Option<&'a BTreeMap<usize, Vec<i32>>>,
    long_confirms: Option<&'a BTreeMap<usize, Vec<i32>>>,
    near_tie: &'a [usize],
}

impl<'a> Settings<'a> {
    pub(super) fn with_learned_gain(self, learned_gain: Option<&'a [i32]>) -> Self {
        if let Some(weights) = learned_gain {
            assert!(weights.len() == GAIN_WIDTH && weights[0] >= 0
                    && weights.iter().all(|w| (-1_000_000..=1_000_000).contains(w)),
                    "learned gain needs a nonnegative cutoff and 18 bounded coefficients");
        }
        Self { learned_gain, ..self }
    }

    pub(super) fn with_breadth(self, breadth: Option<Breadth<'a>>) -> Self {
        assert!(breadth.is_none_or(|mode| self.learned_gain.is_some() && self.horizon == 240
            && self.extension.is_none()
            && (self.limit == 4 || self.limit == 2 && matches!(mode, Breadth::Trace))),
            "forecast breadth needs learned gain, a fixed 240-tick horizon and an appropriate limit");
        if let Some(Breadth::Learned(weights)) = breadth {
            assert!(weights.len() == BREADTH_WIDTH && weights.iter().all(|w| (-1_000_000..=1_000_000).contains(w)),
                    "learned forecast breadth needs seven bounded coefficients");
        }
        Self { breadth, ..self }
    }

    pub(super) fn reports_breadth(self) -> bool {
        self.breadth.is_some()
    }

    pub(super) fn with_breadth_batch(self, enabled: bool) -> Self {
        assert!(!enabled || self.limit == 4 && matches!(self.breadth, Some(Breadth::Trace | Breadth::Learned(_))),
                "breadth batch needs limit four and either trace or learned breadth");
        Self { breadth_batch: enabled, ..self }
    }

    pub(super) fn batches_breadth(self) -> bool {
        self.breadth_batch
    }

    pub(super) fn with_long_confirms(self, confirms: &'a BTreeMap<usize, Vec<i32>>) -> Self {
        assert!(confirms.is_empty() || (self.horizon == 160 && self.limit == 3 && self.extension == Some(320)
                && self.early_stop.is_none() && self.calibration.is_none()
                && matches!(self.ranker, Ranker::Fixed | Ranker::Static(_))),
                "long confirmations need three unscreened 160/320-tick forecasts without early stops or calibration");
        Self { long_confirms: (!confirms.is_empty()).then_some(confirms), ..self }
    }

    pub(super) fn reports_long_confirm(self) -> bool {
        self.long_confirms.is_some()
    }

    fn long_confirm_model(self, index: usize) -> Option<&'a [i32]> {
        self.long_confirms.and_then(|confirms| confirms.get(&index)).map(Vec::as_slice)
    }

    fn observes_long_confirm(self) -> bool {
        self.long_confirms.is_some_and(|confirms| confirms.values().any(|weights| !weights.is_empty()))
    }

    pub(super) fn with_slate_repairs(self, repairs: &'a BTreeMap<usize, Vec<i32>>) -> Self {
        Self { slate_repairs: (!repairs.is_empty()).then_some(repairs), ..self }
    }

    pub(super) fn extends(self) -> bool {
        self.extension.is_some()
    }

    pub(super) fn uses_paired_slot(self) -> bool {
        self.pair_slot.is_some()
    }

    pub(super) fn reports_near_tie(self) -> bool {
        !self.near_tie.is_empty()
    }

    pub(super) fn with_near_tie(self, near_tie: &'a [usize]) -> Self {
        assert!(near_tie.is_empty() || (self.horizon == 160 && self.limit == 3 && self.extension == Some(320)
                && self.early_stop.is_none() && self.calibration.is_none()
                && matches!(self.ranker, Ranker::Fixed | Ranker::Static(_))),
                "near-tie rechecks need three unscreened 160/320-tick forecasts without early stops or calibration");
        Self { near_tie, ..self }
    }

    pub(super) fn with_fixed_swap(self, fixed_swap: bool) -> Self {
        assert!(!fixed_swap || (self.limit == 3 && self.horizon == 160 && self.early_stop.is_none()
            && self.diversity.is_none() && self.calibration.is_none() && self.pair_slot.is_none()
            && matches!(self.ranker, Ranker::Static(_))),
            "fixed swaps need three unscreened 160-tick forecasts and no other ranker overrides");
        Self { fixed_swap, ..self }
    }

    pub(super) fn with_slate_prior(self, slate_prior: Option<&'a [i32]>, anchored_slate: Option<usize>,
                                   fill_slate_pair: Option<usize>) -> Self {
        assert!(slate_prior.is_none_or(|prior| prior.len() == INTERACTION_FEATURE_COUNT
            && prior.iter().all(|w| (-1_000_000..=1_000_000).contains(w))
            && self.limit == 3 && self.horizon == 160 && self.early_stop.is_none()
            && self.diversity.is_none() && self.calibration.is_none() && self.pair_slot.is_none()
            && matches!(self.ranker, Ranker::Static(_))),
            "slate scoring needs a bounded 90-weight prior and three unscreened 160-tick forecasts");
        Self { slate_prior, anchored_slate, fill_slate_pair, ..self }
    }

    fn uses_fixed_swap(self, weights: &[i32]) -> bool {
        self.fixed_swap && weights.len() == FIXED_SWAP_WIDTH
    }

    fn active(self, weights: &[i32]) -> bool {
        self.uses_fixed_swap(weights) || self.slate_prior.is_some() && weights.len() == SLATE_WIDTH
            || weights.iter().any(|&weight| weight != 0)
    }

    pub(super) fn followup_horizon(self) -> u32 {
        assert!(self.limit == 2 && self.horizon >= 2 && self.early_stop.is_none()
            && self.extension.is_none() && self.diversity.is_none() && self.calibration.is_none()
            && self.pair_slot.is_none() && !self.fixed_swap && self.slate_prior.is_none()
            && matches!(self.ranker, Ranker::Fixed | Ranker::Static(_)),
            "contact follow-up needs two fixed or static forecasts without extensions");
        self.horizon / 2
    }

    fn with_paired_slot(self, pair_slot: Option<PairSlot<'a>>) -> Self {
        if let Some(slot) = pair_slot {
            assert!(self.limit == 3 && self.early_stop.is_none() && self.diversity.is_none() && self.calibration.is_none()
                && matches!(self.ranker, Ranker::Static(weights) if weights.len() == INTERACTION_FEATURE_COUNT),
                "a paired slot needs three static forecasts and shared 90-feature ordinary weights");
            if let PairSlot::Learned(weights) = slot {
                assert!((weights.len() == PAIR_SLOT_WIDTH || slot.uses_geometry())
                    && weights.iter().all(|w| (-1_000_000..=1_000_000).contains(w)),
                "the paired slot needs 181 bounded coefficients or 193 with geometry");
            }
        }
        Self { pair_slot, ..self }
    }

    pub(super) fn validate_batch_slots(self, policies: &'a [Vec<i32>], slots: &[Option<PairSlot<'a>>]) {
        for (weights, &slot) in policies.iter().zip(slots) {
            Self { ranker: Ranker::Static(weights), ..self }.with_paired_slot(slot);
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Work {
    baseline_ticks: u32,
    screen_ticks: u32,
    final_ticks: u32,
    screened: u32,
    finalists: u32,
    extended: u32,
    recheck_ticks: u32,
    confirm_ticks: u32,
    paired_slot: Option<[usize; 3]>,
    fixed_swap: Option<(usize, [usize; 3])>,
    slate: Vec<[usize; 3]>,
    breadth: Option<[i64; BREADTH_WIDTH]>,
}

impl Work {
    pub(super) fn as_array(&self) -> [u32; 5] {
        [self.baseline_ticks, self.screen_ticks, self.final_ticks, self.screened, self.finalists]
    }

    pub(super) fn measurements(&self, settings: Settings<'_>, show_paired_slot: bool) -> String {
        let mut output = format!("\t{:?}", self.as_array());
        if settings.extends() {
            write!(output, "\t{}", self.extended).unwrap();
        }
        if settings.reports_near_tie() {
            write!(output, "\t{}", self.recheck_ticks).unwrap();
        }
        if settings.reports_long_confirm() {
            write!(output, "\t{}", self.confirm_ticks).unwrap();
        }
        if show_paired_slot {
            write!(output, "\t{:?}", self.paired_slot.unwrap_or([3, 0, 0])).unwrap();
        }
        if settings.fixed_swap {
            let swap = self.fixed_swap.map_or([-1, 3, 0, 0], |(index, [kind, first, second])| {
                [index as i64, kind as i64, first as i64, second as i64]
            });
            write!(output, "\t{swap:?}").unwrap();
        }
        if settings.slate_prior.is_some() {
            write!(output, "\t{:?}", self.slate).unwrap();
        }
        if settings.reports_breadth() {
            if let Some(inputs) = self.breadth {
                write!(output, "\t{inputs:?}").unwrap();
            } else {
                output.push_str("\tnull");
            }
        }
        output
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
    diversity: Option<u32>,
    calibration: Option<&'a [i32]>,
    pair_slot: Option<PairSlot<'a>>,
) -> Option<Settings<'a>> {
    let Some(horizon) = horizon else {
        assert!(limit.is_none() && screen.is_none() && weights.is_none() && early_stop.is_none()
                && extension.is_none() && diversity.is_none() && calibration.is_none() && pair_slot.is_none(),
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
    assert!(early_stop.is_none_or(|stop| (1..=limit).contains(&stop.min_finalists)),
            "minimum finalists must fit the forecast candidate limit");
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
    assert!(diversity.is_none_or(|percent| (1..=100).contains(&percent)
        && matches!(ranker, Ranker::Static(weights) if weights.len() == INTERACTION_FEATURE_COUNT)),
        "forecast diversity needs 1 to 100 percent and one shared 90-feature ranker");
    assert!(calibration.is_none_or(|weights| horizon == 160 && screen.is_none()
        && weights.len() == CALIBRATION_WIDTH && weights.iter().all(|w| (-1_000_000..=1_000_000).contains(w))),
        "forecast calibration needs 22 bounded coefficients and an unscreened 160-tick forecast");
    Some(Settings { horizon, limit, ranker, rounded_scores, early_stop, extension, diversity, calibration, learned_gain: None, breadth: None, breadth_batch: false,
                    pair_slot: None, fixed_swap: false, slate_prior: None, anchored_slate: None, fill_slate_pair: None,
                    slate_repairs: None, long_confirms: None, near_tie: &[] }
        .with_paired_slot(pair_slot))
}

fn round_metric(value: f64) -> f64 {
    (value * 1_000_000.0).round_ties_even() / 1_000_000.0
}

fn calibrated_outcome(points: [MatchOutcome; 3], weights: &[i32]) -> f64 {
    let end = points[2];
    if end.own_armed == 0 || end.opp_armed == 0 {
        return f64::from(end.win);
    }
    let inputs = points.into_iter().flat_map(|point| {
        [
            f64::from(point.win),
            f64::from(point.own_alive - point.opp_alive) / 4.0,
            f64::from(point.own_armed) / 4.0,
            f64::from(point.opp_armed) / 4.0,
            round_metric(point.own_dmg_pct),
            round_metric(point.opp_dmg_pct),
            (round_metric(point.score) / 800.0).clamp(-1.0, 1.0),
        ]
    });
    let sum = std::iter::once(1.0).chain(inputs).zip(weights)
        .map(|(input, &weight)| input * f64::from(weight)).sum::<f64>();
    (sum / CALIBRATION_SCALE).clamp(-1.0, 1.0)
}

fn final_preview(
    world: &mut BlastRange, state: &RecordedDecision, end: u32, weights: Option<&[i32]>,
) -> (MatchOutcome, f64) {
    let Some(weights) = weights else { return (advance_contact_preview(world, end, state.allied), 0.0); };
    let points = forecast_points(world, state, end);
    (points[2], calibrated_outcome(points, weights))
}

fn forecast_points(world: &mut BlastRange, state: &RecordedDecision, end: u32) -> [MatchOutcome; 3] {
    let tick = state.frame.tick();
    [
        tick.saturating_add(SCREEN_CHECKPOINTS[0]).min(end),
        tick.saturating_add(SCREEN_CHECKPOINTS[1]).min(end),
        end,
    ].map(|checkpoint| advance_contact_preview(world, checkpoint, state.allied))
}

fn gain_features(trial: MatchOutcome, control: MatchOutcome) -> [i64; 6] {
    // Match the millionth-resolution outcome observations exported to the trainer.
    let micros = |value: f64| (value * 1_000_000.0).round_ties_even() as i64;
    [
        i64::from(trial.win - control.win) * (GAIN_SCALE / 2),
        i64::from((trial.own_alive - trial.opp_alive) - (control.own_alive - control.opp_alive)) * (GAIN_SCALE / 8),
        i64::from((trial.own_armed - trial.opp_armed) - (control.own_armed - control.opp_armed)) * (GAIN_SCALE / 8),
        micros(trial.own_dmg_pct) - micros(control.own_dmg_pct),
        micros(trial.opp_dmg_pct) - micros(control.opp_dmg_pct),
        (micros(trial.score) - micros(control.score)) / 750,
    ].map(|value| value.clamp(-GAIN_SCALE, GAIN_SCALE))
}

fn learned_gain_score(trial: [MatchOutcome; 3], control: [MatchOutcome; 3], weights: &[i32]) -> i64 {
    trial.into_iter().zip(control).flat_map(|(trial, control)| gain_features(trial, control))
        .zip(weights).map(|(input, &weight)| input * i64::from(weight)).sum()
}

fn breadth_inputs(first: (i64, usize), next: (i64, usize), cutoff: i64, control: MatchOutcome)
    -> [i64; BREADTH_WIDTH]
{
    let best = first.0.max(next.0);
    let second = first.0.min(next.0);
    let armed = |count: i32| (i64::from(count) * GAIN_SCALE / 10).min(GAIN_SCALE);
    [
        GAIN_SCALE,
        ((best - cutoff) / GAIN_SCALE).clamp(-GAIN_SCALE, GAIN_SCALE),
        ((second - cutoff) / GAIN_SCALE).clamp(-GAIN_SCALE, GAIN_SCALE),
        armed(control.own_armed),
        armed(control.opp_armed),
        i64::from(control.win) * GAIN_SCALE,
        i64::from(first.1 == next.1) * GAIN_SCALE,
    ]
}

#[test]
fn breadth_observer_always_continues_and_the_model_uses_a_strict_cutoff() {
    let mut inputs = [0; BREADTH_WIDTH];
    inputs[0] = GAIN_SCALE;
    inputs[3] = 9 * GAIN_SCALE / 10;
    assert!(Breadth::Trace.widens(inputs));
    assert!(!Breadth::Learned(&[0; BREADTH_WIDTH]).widens(inputs));
    assert!(Breadth::Learned(&[-800, 0, 0, 1000, 0, 0, 0]).widens(inputs));
    assert!(!Breadth::Learned(&[-900, 0, 0, 1000, 0, 0, 0]).widens(inputs));
}

#[test]
fn confidence_breadth_checks_the_current_order_and_both_armed_sides() {
    let margin = LEARNED_EXTEND_MARGIN / GAIN_SCALE;
    let mut inputs = [GAIN_SCALE, -margin, -2 * margin, GAIN_SCALE, GAIN_SCALE, 0, 0];
    assert!(Breadth::Confidence.widens(inputs));
    inputs[1] -= 1;
    assert!(!Breadth::Confidence.widens(inputs));
    inputs[1] = 4 * margin;
    inputs[2] = 3 * margin;
    assert!(Breadth::Confidence.widens(inputs));
    inputs[4] = 0;
    assert!(!Breadth::Confidence.widens(inputs));
}

struct LearnedTrial {
    plan: Plan,
    world: BlastRange,
    tape: Option<Tape>,
    points: [MatchOutcome; 3],
    gain: i64,
}

impl LearnedTrial {
    fn priority(&self) -> (i64, Reverse<[usize; 3]>) {
        (self.gain, Reverse(contact_key(self.plan)))
    }
}

fn check_learned_trial(mut world: BlastRange, plan: Plan, state: &RecordedDecision, end: u32,
                       control: [MatchOutcome; 3], weights: &[i32], capture: Option<&watch::Capture<'_>>)
    -> (LearnedTrial, u32)
{
    let start = world.tick;
    let tape = capture.and_then(|replays| replays.snapshot(&world));
    let points = forecast_points(&mut world, state, end);
    let gain = learned_gain_score(points, control, weights);
    let ticks = world.tick - start;
    (LearnedTrial { plan, world, tape, points, gain }, ticks)
}

pub(super) struct BreadthResult {
    pub(super) mode: &'static str,
    pub(super) plan: Option<Plan>,
    pub(super) outcome: MatchOutcome,
    pub(super) work: Work,
}

pub(super) fn select_breadth_batch(
    mut original: BlastRange,
    origin: &impl Fn() -> BlastRange,
    state: Option<&RecordedDecision>,
    end: u32,
    allied: bool,
    settings: Settings<'_>,
    contexts: &context::ByAction,
    capture: Option<&watch::Capture<'_>>,
) -> (Vec<BreadthResult>, [u32; 2]) {
    let weights = settings.learned_gain.expect("validated learned gain");
    let cutoff = i64::from(weights[0]) * GAIN_SCALE;
    let mut trials = Vec::with_capacity(settings.limit);
    let mut work = Work::default();
    let mut narrow_work = None;
    let control_tape = state.and_then(|_| capture?.snapshot(&original));
    if let Some(state) = state {
        let plans = state.contact_options();
        if !plans.is_empty() {
            let horizon = state.frame.tick().saturating_add(settings.horizon).min(end);
            let start = original.tick;
            let control = forecast_points(&mut original, state, horizon);
            work.baseline_ticks = original.tick - start;
            visit_ranked(&plans, state, settings, contexts, |plan| {
                let Some(world) = apply_contact_plan(origin(), state, plan) else { return Visit::Reject; };
                let (trial, ticks) = check_learned_trial(world, plan, state, horizon, control, &weights[1..], capture);
                work.final_ticks += ticks;
                work.finalists += 1;
                trials.push(trial);
                if let [first, second] = trials.as_slice() {
                    let proposal = |trial: &LearnedTrial| (trial.gain, contact_key(trial.plan)[0]);
                    work.breadth = Some(breadth_inputs(proposal(first), proposal(second), cutoff, control[2]));
                    narrow_work = Some(work.clone());
                }
                Visit::Accept
            });
        }
    }
    let best = |limit| trials.iter().take(limit).enumerate()
        .filter(|(_, trial)| trial.gain > cutoff)
        .min_by_key(|(_, trial)| Reverse(trial.priority())).map(|(index, _)| index);
    let two = best(2);
    let four = best(settings.limit);
    let narrow_work = narrow_work.unwrap_or_else(|| work.clone());
    let mut modes = vec![("two", two, narrow_work.clone()), ("four", four, work.clone())];
    if let Some(model @ Breadth::Learned(_)) = settings.breadth {
        for (name, policy) in [("model", model), ("confidence", Breadth::Confidence)] {
            let wide = work.breadth.is_some_and(|inputs| policy.widens(inputs));
            modes.push(if wide { (name, four, work.clone()) } else { (name, two, narrow_work.clone()) });
        }
    }
    let watched = modes.iter().find_map(|&(name, index, _)| (name == "model").then_some(index));

    // Drop unselected worlds before continuing the branches needed by the table.
    let mut continuations: BTreeMap<_, _> = trials.into_iter().enumerate()
        .filter(|(index, _)| modes.iter().any(|(_, choice, _)| *choice == Some(*index)))
        .map(|(index, trial)| (Some(index), (Some(trial.plan), trial.world, trial.tape))).collect();
    if modes.iter().any(|(_, index, _)| index.is_none()) {
        continuations.insert(None, (None, original, control_tape));
    } else {
        drop(original);
    }
    let mut terminal_ticks = 0;
    let outcomes: BTreeMap<_, _> = continuations.into_iter().map(|(index, (plan, world, tape))| {
        let start = world.tick;
        let finished = match capture.filter(|_| Some(index) == watched) {
            Some(capture) => capture.finish_breadth(world, end, allied, plan, tape),
            None => finish_trial_world(world, end),
        };
        terminal_ticks += finished.tick - start;
        (index, (plan, assess_match(&finished, allied)))
    }).collect();
    let rows = modes.into_iter().map(|(mode, index, work)| {
        let (plan, outcome) = outcomes[&index];
        BreadthResult { mode, plan, outcome, work }
    }).collect();
    (rows, [work.baseline_ticks + work.final_ticks, terminal_ticks])
}

fn learned_gains_are_close(gains: impl Iterator<Item = i64>, cutoff: i64) -> bool {
    let mut leading = i64::MIN;
    let mut runner_up = i64::MIN;
    for gain in std::iter::once(cutoff).chain(gains) {
        if gain > leading {
            runner_up = leading;
            leading = gain;
        } else {
            runner_up = runner_up.max(gain);
        }
    }
    leading.saturating_sub(runner_up) <= LEARNED_EXTEND_MARGIN
}

#[cfg(test)]
#[test]
fn learned_extension_considers_continuation_and_both_alternatives() {
    let margin = LEARNED_EXTEND_MARGIN;
    assert!(!learned_gains_are_close(std::iter::empty(), 0));
    assert!(learned_gains_are_close([-margin].into_iter(), 0));
    assert!(!learned_gains_are_close([-margin - 1].into_iter(), 0));
    assert!(learned_gains_are_close([margin * 5, margin * 4].into_iter(), 0));
    assert!(!learned_gains_are_close([margin * 5, margin * 2].into_iter(), 0));
}

pub(super) fn select_watched_gain(
    original: &mut BlastRange,
    origin: &impl Fn() -> BlastRange,
    state: &RecordedDecision,
    settings: Settings<'_>,
    contexts: &context::ByAction,
    capture: &mut watch::Capture<'_>,
) -> (Option<(Plan, BlastRange)>, Work) {
    let weights = settings.learned_gain.expect("learned watch forecast");
    select_by_learned_gain(original, origin, state, settings, contexts, &state.contact_options(),
                           weights, Some(capture))
}

fn select_by_learned_gain(
    original: &mut BlastRange,
    origin: &impl Fn() -> BlastRange,
    state: &RecordedDecision,
    settings: Settings<'_>,
    contexts: &context::ByAction,
    plans: &[Plan],
    weights: &[i32],
    mut capture: Option<&mut watch::Capture<'_>>,
) -> (Option<(Plan, BlastRange)>, Work) {
    let end = state.frame.tick().saturating_add(settings.horizon).min(state.end);
    let longer = settings.extension.map(|horizon| state.frame.tick().saturating_add(horizon).min(state.end))
        .filter(|&long| long > end);
    let start = original.tick;
    if let Some(replays) = capture.as_deref_mut() {
        replays.start_control(original);
    }
    if plans.is_empty() {
        if let Some(replays) = capture.as_deref().filter(|_| settings.extends()) {
            replays.publish_horizon(settings.horizon);
        }
        return (None, Work { baseline_ticks: original.tick - start, ..Work::default() });
    }
    let mut control = forecast_points(original, state, end);
    let mut work = Work { baseline_ticks: original.tick - start, ..Work::default() };
    let cutoff = i64::from(weights[0]) * GAIN_SCALE;
    let mut trials = Vec::<LearnedTrial>::new();
    let mut first_proposal = None;
    visit_ranked(plans, state, settings, contexts, |plan| {
        let Some(world) = apply_contact_plan(origin(), state, plan) else { return Visit::Reject; };
        let (trial, ticks) = check_learned_trial(world, plan, state, end, control, &weights[1..], capture.as_deref());
        let gain = trial.gain;
        work.final_ticks += ticks;
        work.finalists += 1;
        if longer.is_some() {
            trials.push(trial);
        } else if gain > cutoff && trials.first().is_none_or(|best| trial.priority() > best.priority()) {
            trials.clear();
            trials.push(trial);
        }
        if let Some(breadth) = settings.breadth.filter(|_| work.finalists <= 2) {
            let proposal = (gain, contact_key(plan)[0]);
            if let Some(first) = first_proposal {
                let inputs = breadth_inputs(first, proposal, cutoff, control[2]);
                work.breadth = Some(inputs);
                if !breadth.widens(inputs) {
                    return Visit::Stop;
                }
            } else {
                first_proposal = Some(proposal);
            }
        }
        Visit::Accept
    });
    if let Some(long) = longer.filter(|_| {
        let large_battle = trials.iter().any(|trial| {
            let point = trial.points[2];
            point.own_armed.min(point.opp_armed) >= LEARNED_EXTEND_ARMED
        });
        large_battle || (learned_gains_are_close(trials.iter().map(|trial| trial.gain), cutoff)
            && trials.iter().any(|trial| both_sides_armed(&trial.world)))
    }) {
        let before = original.tick;
        control[2] = advance_contact_preview(original, long, state.allied);
        work.baseline_ticks += original.tick - before;
        for trial in &mut trials {
            let before = trial.world.tick;
            trial.points[2] = advance_contact_preview(&mut trial.world, long, state.allied);
            let extra = trial.world.tick - before;
            work.final_ticks += extra;
            work.extended += u32::from(extra > 0);
            trial.gain = learned_gain_score(trial.points, control, &weights[1..]);
        }
    }
    let best = trials.into_iter().filter(|trial| trial.gain > cutoff).max_by_key(LearnedTrial::priority);
    if let Some(replays) = capture.as_deref() {
        if let Some(long) = settings.extension {
            replays.publish_horizon(if work.extended > 0 { long } else { settings.horizon });
        }
    }
    (best.map(|trial| {
        if let Some(replays) = capture {
            replays.selected = trial.tape;
        }
        (trial.plan, trial.world)
    }), work)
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

fn can_extend(gain: f64, world: &BlastRange) -> bool {
    (-MIN_GAIN..MIN_GAIN).contains(&gain) && both_sides_armed(world)
}

fn near_tie(best: f64, runner_up: f64) -> bool {
    runner_up >= MIN_GAIN && best - runner_up < MIN_GAIN
}

#[derive(Clone, Copy)]
struct LatePreview {
    outcome: MatchOutcome,
    ticks: u32,
    exchange: [u32; 12],
}

impl LatePreview {
    fn active(self) -> bool {
        self.outcome.own_armed > 0 && self.outcome.opp_armed > 0
    }

    fn observed(self) -> impl Iterator<Item = i64> {
        const LIMITS: [u32; 14] = [4, 4, 4, 4, 80, 80, 8, 8, 8, 8, 1024, 1024, 8, 8];
        [self.outcome.own_armed as u32, self.outcome.opp_armed as u32].into_iter().chain(self.exchange)
            .zip(LIMITS).map(|(value, limit)| i64::from(value.min(limit)) * CONTACT_FEATURE_SCALE / i64::from(limit))
    }
}

fn extend_branch(world: &mut BlastRange, end: u32, allied: bool, observe: bool) -> LatePreview {
    let start = world.tick;
    let outcome = advance_contact_preview(world, end, allied);
    let exchange = if observe && outcome.own_armed > 0 && outcome.opp_armed > 0 { exchange_inputs(world, allied) } else { [0; 12] };
    LatePreview { outcome, ticks: world.tick - start, exchange }
}

fn needs_confirmation(weights: Option<&[i32]>, plan: Plan, root: LatePreview, branch: LatePreview) -> bool {
    let Some(weights) = weights else { return false; };
    if !root.active() || !branch.active() {
        return false;
    }
    if weights.is_empty() {
        return true;
    }
    let kind = contact_key(plan)[0];
    let input = std::iter::once(CONTACT_FEATURE_SCALE)
        .chain(SWAP_KINDS.map(|k| CONTACT_FEATURE_SCALE * i64::from(k == kind)))
        .chain(root.observed()).chain(branch.observed());
    let (gain, harm) = weights.split_at(CONFIRM_WIDTH);
    let (gain, harm) = input.zip(gain.iter().zip(harm)).fold((0, 0), |(gain, harm), (value, (&g, &h))| {
        (gain + value * i64::from(g), harm + value * i64::from(h))
    });
    2 * gain.max(0) - 3 * harm.max(0) >= 2 * CONFIRM_MARGIN * CONTACT_FEATURE_SCALE
}

fn keeps_confirmed_choice(root: LatePreview, branch: LatePreview) -> bool {
    match (root.active(), branch.active()) {
        (false, false) => branch.outcome.win >= root.outcome.win,
        (false, true) if root.outcome.win != 0 => root.outcome.win == -1,
        (true, false) if branch.outcome.win != 0 => branch.outcome.win == 1,
        _ => round_metric(round_metric(branch.outcome.score) - round_metric(root.outcome.score)) >= MIN_GAIN,
    }
}

fn finalize_confirmation(root: LatePreview, branch: LatePreview, work: &mut Work) -> bool {
    work.baseline_ticks += root.ticks;
    work.final_ticks += branch.ticks;
    work.confirm_ticks = root.ticks + branch.ticks;
    keeps_confirmed_choice(root, branch)
}

pub(super) fn fixed_contact_order(state: &RecordedDecision, contexts: &context::ByAction) -> Vec<Plan> {
    rank_plans(&state.contact_options(), state, Ranker::Fixed, contexts)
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

fn rank_features(state: &RecordedDecision, plan: Plan, contexts: &context::ByAction) -> [i64; INTERACTION_FEATURE_COUNT] {
    let base = state.features(plan, state.frame.tick());
    let observed = contexts.get(&contact_key(plan)).unwrap_or(&[0; context::COUNT]);
    let mut features = [0; INTERACTION_FEATURE_COUNT];
    for (out, input) in features.iter_mut().zip(base.into_iter().chain(*observed).chain(context::interactions(&base, observed))) {
        *out = input;
    }
    features
}

fn pair_score(weights: &[i32], left: &[i64; INTERACTION_FEATURE_COUNT], right: &[i64; INTERACTION_FEATURE_COUNT],
              incumbent: &[i64; INTERACTION_FEATURE_COUNT], geometry: &[i64]) -> i64 {
    let midpoint = left.iter().zip(right).zip(incumbent).map(|((&a, &b), &other)| (a + b) / 2 - other);
    let gaps = left.iter().zip(right).map(|(&a, &b)| (a - b).abs() / 2);
    std::iter::once(CONTACT_FEATURE_SCALE).chain(midpoint).chain(gaps).chain(geometry.iter().copied()).zip(weights)
        .map(|(input, &weight)| input * i64::from(weight)).sum()
}

type PreparedSwap = (Vec<(Plan, BlastRange)>, Option<(usize, [usize; 3])>);

fn fixed_swap_shortlist(
    plans: &[Plan],
    state: &RecordedDecision,
    contexts: &context::ByAction,
    origin: &impl Fn() -> BlastRange,
    weights: &[i32],
) -> PreparedSwap {
    let mut admitted = BTreeMap::new();
    let mut fixed: Vec<_> = rank_plans(plans, state, Ranker::Fixed, contexts).into_iter().filter_map(|plan| {
        let world = apply_contact_plan(origin(), state, plan);
        admitted.insert(plan, world.is_some());
        world.map(|world| (plan, world))
    }).take(3).collect();
    if fixed.len() != 3 || weights.iter().all(|&weight| weight == 0) {
        return (fixed, None);
    }
    let features: BTreeMap<_, _> = plans.iter().map(|&plan| (plan, rank_features(state, plan, contexts))).collect();
    let moves: Vec<_> = plans.iter().filter_map(|plan| match plan { Plan::Move(id) => Some(*id), _ => None }).collect();
    let pairs = state.paired_moves(&moves);
    let fixed_plans = [fixed[0].0, fixed[1].0, fixed[2].0];
    let mut ranked = Vec::new();
    for candidate in plans.iter().copied().chain(pairs).filter(|plan| !fixed_plans.contains(plan)) {
        let key = contact_key(candidate);
        let (inputs, gaps): ([i64; INTERACTION_FEATURE_COUNT], [i64; INTERACTION_FEATURE_COUNT]) = match candidate {
            Plan::MovePair(first, second) => {
                let left = features[&Plan::Move(first)];
                let right = features[&Plan::Move(second)];
                (std::array::from_fn(|i| (left[i] + right[i]) / 2),
                 std::array::from_fn(|i| (left[i] - right[i]).abs() / 2))
            }
            _ => (features[&candidate], [0; INTERACTION_FEATURE_COUNT]),
        };
        for (index, old) in fixed_plans.into_iter().enumerate() {
            let old_kind = contact_key(old)[0];
            let other_count = fixed_plans.iter().enumerate()
                .filter(|&(position, plan)| position != index && contact_key(*plan)[0] == key[0]).count();
            let scale = |flag| CONTACT_FEATURE_SCALE * i64::from(flag);
            let flags = std::iter::once(CONTACT_FEATURE_SCALE)
                .chain(SWAP_KINDS.map(|kind| scale(kind == key[0])))
                .chain(SWAP_KINDS.map(|kind| scale(kind == old_kind)))
                .chain((0..3).map(|position| scale(index == position)))
                .chain(std::iter::once(CONTACT_FEATURE_SCALE * other_count as i64));
            let difference = inputs.into_iter().zip(features[&old]).map(|(new, previous)| new - previous);
            let score: i64 = flags.chain(difference).chain(gaps).zip(weights)
                .map(|(feature, &weight)| feature * i64::from(weight)).sum();
            if score > 0 {
                ranked.push((Reverse(score), index, key, candidate));
            }
        }
    }
    ranked.sort_unstable();
    for (_, index, key, plan) in ranked {
        if let Plan::MovePair(first, second) = plan {
            if ![Plan::Move(first), Plan::Move(second)].into_iter().all(|parent| {
                *admitted.entry(parent).or_insert_with(|| apply_contact_plan(origin(), state, parent).is_some())
            }) {
                continue;
            }
        }
        if let Some(world) = apply_contact_plan(origin(), state, plan) {
            fixed[index] = (plan, world);
            return (fixed, Some((index, key)));
        }
    }
    (fixed, None)
}

fn repair_components(plan: Plan) -> [Option<(usize, usize)>; 2] {
    let [kind, a, b] = contact_key(plan);
    match kind {
        0 => [Some((0, a)), None],
        1 => [Some((1, b)), None],
        2 => [Some((0, a)), Some((1, b))],
        _ => [Some((1, a)), Some((1, b))],
    }
}

fn repair_slate(
    chosen: [Plan; 3],
    fixed: &[Plan],
    prior: &[i32],
    weights: &[i32],
    features: impl Fn(Plan) -> [i64; INTERACTION_FEATURE_COUNT],
) -> [Plan; 3] {
    let scale = CONTACT_FEATURE_SCALE;
    let support = |vector: &[i64; INTERACTION_FEATURE_COUNT]| -> i64 {
        vector.iter().zip(prior).map(|(&a, &b)| a * i64::from(b)).sum()
    };
    let mut best = None;
    for (slot, &add) in fixed.iter().take(3).enumerate() {
        if chosen.contains(&add) {
            continue;
        }
        let add_features = features(add);
        let add_support = support(&add_features);
        for (index, drop) in chosen.into_iter().enumerate() {
            let left = chosen[(index + 1) % 3];
            let right = chosen[(index + 2) % 3];
            let covered = [repair_components(left), repair_components(right)];
            let novelty = |plan| repair_components(plan).into_iter().flatten()
                .filter(|part| !covered.iter().flatten().any(|entry| *entry == Some(*part))).count() as i64 * (scale / 2);
            let drop_features = features(drop);
            let drop_support = support(&drop_features);
            let left_features = features(left);
            let right_features = features(right);
            let relative = ((add_support - drop_support) / REPAIR_WEIGHT_SCALE).clamp(-2 * scale, 2 * scale);
            let previous = (drop_support / REPAIR_WEIGHT_SCALE).clamp(-2 * scale, 2 * scale);
            let flags = std::iter::once(scale)
                .chain(SWAP_KINDS.map(|kind| scale * i64::from(contact_key(add)[0] == kind)))
                .chain(SWAP_KINDS.map(|kind| scale * i64::from(contact_key(drop)[0] == kind)))
                .chain([scale * (2 - slot as i64) / 2, novelty(add), novelty(drop), relative, previous]);
            let shift = add_features.iter().zip(drop_features).map(|(&a, d)| a - d);
            let relation = add_features.iter().zip(left_features).zip(right_features).map(|((&a, l), r)| a - (l + r) / 2);
            let context = [1, 2, 3].into_iter().chain(FEATURE_COUNT..FEATURE_COUNT + 8).map(|i| add_features[i]);
            let encoded = flags.chain(shift).chain(relation).chain(context);
            let score: i64 = if weights.len() == REPAIR_WIDTH {
                2 * encoded.zip(weights).map(|(input, &weight)| input * i64::from(weight)).sum::<i64>()
            } else {
                let (benefit, harm) = weights.split_at(REPAIR_WIDTH);
                let (gain, loss) = encoded.zip(benefit.iter().zip(harm)).fold((0, 0), |(gain, loss), (x, (&b, &h))| {
                    (gain + x * i64::from(b), loss + x * i64::from(h))
                });
                2 * gain.max(0) - 3 * loss.max(0)
            };
            let candidate = (Reverse(score), add, drop);
            if score >= 2 * REPAIR_MARGIN * scale && best.is_none_or(|old| candidate < old) {
                best = Some(candidate);
            }
        }
    }
    let Some((_, add, drop)) = best else { return chosen; };
    let mut repaired = chosen.map(|plan| if plan == drop { add } else { plan });
    repaired.sort_unstable();
    repaired
}

fn learned_slate(
    plans: &[Plan],
    state: &RecordedDecision,
    contexts: &context::ByAction,
    origin: &impl Fn() -> BlastRange,
    weights: &[i32],
    settings: Settings<'_>,
    policy_index: usize,
) -> Vec<Plan> {
    let prior = settings.slate_prior.expect("validated slate prior");
    let anchored = settings.anchored_slate == Some(policy_index);
    let mut admitted = BTreeMap::new();
    let mut accept = |plan| *admitted.entry(plan)
        .or_insert_with(|| apply_contact_plan(origin(), state, plan).is_some());
    let mut ordinary: Vec<_> = rank_plans(plans, state, Ranker::Static(prior), contexts).into_iter()
        .filter(|&plan| accept(plan)).take(4).collect();
    if settings.fill_slate_pair == Some(policy_index) {
        if let [Plan::Move(left), Plan::Move(right)] = ordinary.as_slice() {
            if let Some(pair) = state.paired_moves(&[*left, *right]).into_iter().find(|&pair| accept(pair)) {
                ordinary.push(pair);
                return ordinary;
            }
        }
    }
    let zero_weights = weights.iter().all(|&weight| weight == 0);
    if ordinary.len() < 3 || (!anchored && zero_weights) {
        return ordinary.into_iter().take(3).collect();
    }
    let mut ordinary_leader = [ordinary[0], ordinary[1], ordinary[2]];
    ordinary_leader.sort_unstable();
    let fixed: Vec<_> = rank_plans(plans, state, Ranker::Fixed, contexts).into_iter()
        .filter(|&plan| accept(plan)).take(4).collect();
    let anchor = anchored.then(|| fixed[0]);
    let mut leader = ordinary_leader;
    if let Some(anchor) = anchor {
        let mut others = ordinary.iter().copied().filter(|&plan| plan != anchor);
        leader = [anchor, others.next().unwrap(), others.next().unwrap()];
        leader.sort_unstable();
        if zero_weights {
            return leader.into();
        }
    }
    let mut pool: BTreeSet<_> = ordinary.into_iter().chain(fixed.iter().copied()).collect();
    let features: BTreeMap<_, _> = plans.iter().map(|&plan| (plan, rank_features(state, plan, contexts))).collect();
    let moves: Vec<_> = plans.iter().filter_map(|plan| match plan { Plan::Move(id) => Some(*id), _ => None }).collect();
    let pairs = state.paired_moves(&moves);
    let pair_inputs: BTreeMap<_, [i64; INTERACTION_FEATURE_COUNT]> = pairs.iter().map(|&pair| {
        let [_, first, second] = contact_key(pair);
        let left = features[&Plan::Move(first)];
        let right = features[&Plan::Move(second)];
        (pair, std::array::from_fn(|i| (left[i] + right[i]) / 2))
    }).collect();
    let mut cheap = pairs.clone();
    cheap.sort_unstable_by_key(|&pair| {
        let key = contact_key(pair);
        (key[1] + key[2], key)
    });
    let mut ranked = pairs;
    ranked.sort_unstable_by_key(|&pair| {
        let score: i64 = pair_inputs[&pair].iter().zip(prior).map(|(&a, &b)| a * i64::from(b)).sum();
        (Reverse(score), contact_key(pair))
    });
    let mut accept_pair = |&pair: &Plan| {
        let [_, first, second] = contact_key(pair);
        accept(Plan::Move(first)) && accept(Plan::Move(second)) && accept(pair)
    };
    pool.extend(cheap.into_iter().find(&mut accept_pair));
    pool.extend(ranked.into_iter().find(&mut accept_pair));
    let pool: Vec<_> = pool.into_iter().collect();

    let aggregate = |slate: [Plan; 3]| {
        let vectors = slate.map(|plan| pair_inputs.get(&plan).unwrap_or_else(|| &features[&plan]));
        let sums: [i64; INTERACTION_FEATURE_COUNT] = std::array::from_fn(|i| vectors.iter().map(|v| v[i]).sum());
        let spread: [i64; INTERACTION_FEATURE_COUNT] = std::array::from_fn(|i| {
            let [a, b, c] = vectors.map(|v| v[i]);
            a.max(b).max(c) - a.min(b).min(c)
        });
        let kinds = SWAP_KINDS.map(|kind| slate.iter().filter(|&&plan| contact_key(plan)[0] == kind).count() as i64);
        (sums, spread, kinds)
    };
    let (base_sums, base_spread, base_kinds) = aggregate(leader);
    let fixed_overlap = |slate: [Plan; 3]| slate.iter()
        .filter(|plan| fixed.iter().take(3).any(|p| p == *plan)).count() as i64;
    // The fitted features subtract the fallback's overlap only when it differs from the ordinary slate.
    let base_overlap = if leader == ordinary_leader { 0 } else { fixed_overlap(leader) };
    let mut best = (Reverse(0), leader);
    for (i, &first) in pool.iter().enumerate() {
        for (j, &second) in pool.iter().enumerate().skip(i + 1) {
            for &third in &pool[j + 1..] {
                let slate = [first, second, third];
                if slate == leader || anchor.is_some_and(|plan| !slate.contains(&plan)) {
                    continue;
                }
                let (sums, spread, kinds) = aggregate(slate);
                let overlap = fixed_overlap(slate) - base_overlap;
                let flags = std::iter::once(CONTACT_FEATURE_SCALE)
                    .chain(kinds.into_iter().zip(base_kinds).map(|(new, old)| CONTACT_FEATURE_SCALE * (new - old)))
                    .chain(std::iter::once(CONTACT_FEATURE_SCALE * overlap));
                let score: i64 = flags.chain(sums.into_iter().zip(base_sums).map(|(new, old)| new - old))
                    .chain(spread.into_iter().zip(base_spread).map(|(new, old)| new - old))
                    .zip(weights).map(|(input, &weight)| input * i64::from(weight)).sum();
                if score > 0 {
                    best = best.min((Reverse(score), slate));
                }
            }
        }
    }
    let chosen = best.1;
    settings.slate_repairs.and_then(|repairs| repairs.get(&policy_index)).map_or(chosen, |repair| {
        repair_slate(chosen, &fixed, prior, repair, |plan| *pair_inputs.get(&plan).unwrap_or_else(|| &features[&plan]))
    }).into()
}

type GeometryByPair = BTreeMap<Plan, [i64; PAIR_GEOMETRY_FEATURE_COUNT]>;

fn observe_pair_geometry(world: &BlastRange, state: &RecordedDecision, plans: &[Plan]) -> GeometryByPair {
    let moves: Vec<_> = plans.iter().filter_map(|plan| match plan { Plan::Move(id) => Some(*id), _ => None }).collect();
    state.paired_moves(&moves).into_iter().map(|plan| {
        let [_, first, second] = contact_key(plan);
        (plan, pair_geometry(world, &state.moves[first], &state.moves[second]))
    }).collect()
}

fn paired_shortlist(
    plans: &[Plan],
    state: &RecordedDecision,
    settings: Settings<'_>,
    contexts: &context::ByAction,
    origin: &impl Fn() -> BlastRange,
    slot: PairSlot<'_>,
    geometry: &GeometryByPair,
) -> Vec<(Plan, BlastRange)> {
    let mut parents = BTreeMap::new();
    let mut ordinary: Vec<_> = rank_plans(plans, state, settings.ranker, contexts).into_iter().filter_map(|plan| {
        let world = apply_contact_plan(origin(), state, plan);
        if let Plan::Move(id) = plan {
            parents.insert(id, world.is_some());
        }
        world.map(|world| (plan, world))
    }).take(settings.limit).collect();
    let moves: Vec<_> = plans.iter().filter_map(|plan| match plan { Plan::Move(id) => Some(*id), _ => None }).collect();
    let pair_plans = state.paired_moves(&moves);
    if pair_plans.is_empty() {
        return ordinary;
    }
    let incumbent = ordinary.get(settings.limit - 1).map_or([0; INTERACTION_FEATURE_COUNT], |(plan, _)| {
        rank_features(state, *plan, contexts)
    });
    let features: BTreeMap<_, _> = match slot {
        PairSlot::Fixed => BTreeMap::new(),
        PairSlot::Learned(_) => moves.iter().map(|&id| (id, rank_features(state, Plan::Move(id), contexts))).collect(),
    };
    let mut ordered: Vec<_> = pair_plans.into_iter().filter_map(|plan| {
        let [_, first, second] = contact_key(plan);
        let score = match slot {
            PairSlot::Fixed => -((first + second) as i64),
            PairSlot::Learned(weights) => {
                let observed: &[i64] = if slot.uses_geometry() { &geometry[&plan] } else { &[] };
                let score = pair_score(weights, &features[&first], &features[&second], &incumbent, observed);
                if score <= 0 {
                    return None;
                }
                score
            }
        };
        Some((Reverse(score), contact_key(plan), plan))
    }).collect();
    ordered.sort_unstable();
    for (_, [_, first, second], plan) in ordered {
        if ![first, second].into_iter().all(|id| *parents.entry(id).or_insert_with(|| {
            apply_contact_plan(origin(), state, Plan::Move(id)).is_some()
        })) {
            continue;
        }
        if let Some(world) = apply_contact_plan(origin(), state, plan) {
            ordinary.truncate(settings.limit - 1);
            ordinary.push((plan, world));
            break;
        }
    }
    ordinary
}

enum Visit {
    Reject,
    Accept,
    Stop,
}

struct DiversePlan {
    plan: Plan,
    key: [usize; 3],
    score: i64,
    features: [f64; INTERACTION_FEATURE_COUNT],
    nearest: f64,
}

fn distance(left: &[f64; INTERACTION_FEATURE_COUNT], right: &[f64; INTERACTION_FEATURE_COUNT]) -> f64 {
    left.iter().zip(right).map(|(x, y)| (x - y) * (x - y)).sum::<f64>().sqrt()
}

fn visit_ranked(
    plans: &[Plan],
    state: &RecordedDecision,
    settings: Settings<'_>,
    contexts: &context::ByAction,
    visit: impl FnMut(Plan) -> Visit,
) {
    let mut visit = visit;
    let mut accepted = 0;
    let mut consider = |plan| match visit(plan) {
        Visit::Reject => (false, false),
        Visit::Accept => {
            accepted += 1;
            (true, accepted >= settings.limit)
        }
        Visit::Stop => (true, true),
    };
    let Some(percent) = settings.diversity else {
        for plan in rank_plans(plans, state, settings.ranker, contexts) {
            if consider(plan).1 {
                break;
            }
        }
        return;
    };
    let Ranker::Static(weights) = settings.ranker else { unreachable!("diversity needs static ranking"); };
    let tick = state.frame.tick();
    let mut center = [0.0; INTERACTION_FEATURE_COUNT];
    let mut pool: Vec<_> = plans.iter().map(|&plan| {
        let key = contact_key(plan);
        let base = state.features(plan, tick);
        let context = contexts.get(&key).unwrap_or(&[0; context::COUNT]);
        let mut features = [0.0; INTERACTION_FEATURE_COUNT];
        let inputs = base.into_iter().chain(*context).chain(context::interactions(&base, context));
        let mut score = 0;
        for (i, (input, &weight)) in inputs.zip(weights).enumerate() {
            features[i] = input as f64;
            center[i] += features[i];
            score += input * i64::from(weight);
        }
        DiversePlan { plan, key, score, features, nearest: f64::INFINITY }
    }).collect();
    for value in &mut center {
        *value /= plans.len() as f64;
    }
    let lo = pool.iter().map(|entry| entry.score).min().expect("nonempty candidate list");
    let hi = pool.iter().map(|entry| entry.score).max().expect("nonempty candidate list");
    let score_range = (hi - lo).max(1) as f64;
    let max_radius = pool.iter().map(|entry| distance(&entry.features, &center)).fold(0.0, f64::max);
    let bonus = f64::from(percent) / (100.0 * (2.0 * max_radius).max(1.0));
    while let Some((index, _)) = pool.iter().enumerate().max_by(|(_, a), (_, b)| {
        let value = |entry: &DiversePlan| (entry.score - hi) as f64 / score_range
            + if entry.nearest.is_finite() { bonus * entry.nearest } else { 0.0 };
        value(a).total_cmp(&value(b)).then_with(|| b.key.cmp(&a.key))
    }) {
        let candidate = pool.swap_remove(index);
        let (accepted, stop) = consider(candidate.plan);
        if stop {
            break;
        }
        if accepted {
            for entry in &mut pool {
                entry.nearest = entry.nearest.min(distance(&entry.features, &candidate.features));
            }
        }
    }
}

pub(super) fn select(
    original: &mut BlastRange,
    origin: &impl Fn() -> BlastRange,
    state: &RecordedDecision,
    settings: Settings<'_>,
    contexts: &context::ByAction,
) -> (Option<(Plan, BlastRange)>, Work) {
    let mut work = Work::default();
    if matches!(settings.ranker, Ranker::Static(weights) if !settings.active(weights)) {
        return (None, work);
    }
    let plans = state.contact_options();
    if plans.is_empty() {
        return (None, work);
    }
    if let Some(weights) = settings.learned_gain {
        return select_by_learned_gain(original, origin, state, settings, contexts, &plans, weights, None);
    }
    let geometry = if settings.pair_slot.is_some_and(PairSlot::uses_geometry) {
        observe_pair_geometry(original, state, &plans)
    } else {
        BTreeMap::new()
    };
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
    let (control, baseline_quality) = final_preview(original, state, end, settings.calibration);
    let control = score(control.score);
    work.baseline_ticks = original.tick - baseline_start;
    let extension = settings.extension.map(at).filter(|&long| long > end && both_sides_armed(original));
    let recheck = settings.extension.map(at).filter(|&long| long > end && settings.near_tie.contains(&0));
    let mut best: Option<ForecastChoice> = None;
    let mut runner_up: Option<ForecastChoice> = None;
    let mut best_stops_search = false;
    let mut veto_short_choice = false;
    let mut uncertain = Vec::new();
    let mut consider = |plan, mut world: BlastRange| {
        let start = world.tick;
        let (outcome, quality) = final_preview(&mut world, state, end, settings.calibration);
        let gain = score(outcome.score) - control;
        work.final_ticks += world.tick - start;
        work.finalists += 1;
        let improves = better_choice(gain, plan, best.as_ref().map(|&(gain, plan, _)| (gain, plan)));
        if improves {
            let previous = best.replace((gain, plan, world));
            if recheck.is_some() {
                runner_up = previous;
            }
            best_stops_search = settings.early_stop.is_some_and(|stop| stop.allows(gain, outcome));
            veto_short_choice = settings.calibration.is_some() && quality <= baseline_quality - CALIBRATION_MARGIN;
            uncertain.clear();
        } else if recheck.is_some() && better_choice(gain, plan, runner_up.as_ref().map(|&(gain, plan, _)| (gain, plan))) {
            runner_up = Some((gain, plan, world));
        } else if extension.is_some() && best.is_none() && can_extend(gain, &world) {
            uncertain.push((plan, world));
        }
        best_stops_search && settings.early_stop.is_some_and(|stop| work.finalists as usize >= stop.min_finalists)
    };
    match (settings.pair_slot, settings.ranker) {
        (Some(slot), _) => {
            let shortlist = paired_shortlist(&plans, state, settings, contexts, origin, slot, &geometry);
            work.paired_slot = shortlist.last().map(|(plan, _)| contact_key(*plan)).filter(|key| key[0] == 4);
            for (plan, world) in shortlist {
                consider(plan, world);
            }
        }
        (None, Ranker::Static(weights)) if settings.uses_fixed_swap(weights) => {
            let (shortlist, swap) = fixed_swap_shortlist(&plans, state, contexts, origin, weights);
            work.fixed_swap = swap;
            for (plan, world) in shortlist {
                consider(plan, world);
            }
        }
        (None, Ranker::Static(weights)) if weights.len() == SLATE_WIDTH && settings.slate_prior.is_some() => {
            let slate = learned_slate(&plans, state, contexts, origin, weights, settings, 0);
            work.slate = slate.iter().copied().map(contact_key).collect();
            for plan in slate {
                consider(plan, apply_contact_plan(origin(), state, plan).expect("accepted slate plan"));
            }
        }
        (None, Ranker::All | Ranker::Fixed | Ranker::Static(_)) => {
            visit_ranked(&plans, state, settings, contexts, |plan| {
                let Some(world) = apply_contact_plan(origin(), state, plan) else { return Visit::Reject; };
                if consider(plan, world) {
                    Visit::Stop
                } else {
                    Visit::Accept
                }
            });
        }
        (None, Ranker::Short(_) | Ranker::Learned(_)) => {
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
    if veto_short_choice {
        return (None, work);
    }
    if let (Some(long), Some((gain, _, world)), Some((second_gain, second, mut second_world))) =
        (recheck, best.as_mut(), runner_up)
    {
        if near_tie(*gain, second_gain) && both_sides_armed(world) && both_sides_armed(&second_world) {
            let leader = extend_branch(world, long, state.allied, false);
            let other = extend_branch(&mut second_world, long, state.allied, false);
            work.recheck_ticks = leader.ticks + other.ticks;
            work.final_ticks += work.recheck_ticks;
            work.extended += 2;
            if score(other.outcome.score) - score(leader.outcome.score) >= MIN_GAIN {
                best = Some((second_gain, second, second_world));
            }
        }
    }
    if let Some(long) = extension.filter(|_| best.is_none() && !uncertain.is_empty()) {
        let observe = settings.observes_long_confirm();
        let control = extend_branch(original, long, state.allied, observe);
        work.baseline_ticks += control.ticks;
        let mut selected = None;
        for (plan, mut world) in uncertain {
            let extended = extend_branch(&mut world, long, state.allied, observe);
            let gain = score(extended.outcome.score) - score(control.outcome.score);
            work.final_ticks += extended.ticks;
            work.extended += 1;
            if better_choice(gain, plan, best.as_ref().map(|&(gain, plan, _)| (gain, plan))) {
                best = Some((gain, plan, world));
                selected = Some((plan, extended));
            }
        }
        if let Some((plan, extended)) = selected {
            let horizon = at(CONFIRM_HORIZON);
            if horizon > long && needs_confirmation(settings.long_confirm_model(0), plan, control, extended) {
                let (_, _, world) = best.as_mut().expect("selected extended branch");
                let root = extend_branch(original, horizon, state.allied, false);
                let branch = extend_branch(world, horizon, state.allied, false);
                if !finalize_confirmation(root, branch, &mut work) {
                    best = None;
                }
            }
        }
    }
    (best.map(|(_, plan, world)| (plan, world)), work)
}

struct CachedBranch {
    gain: f64,
    ticks: u32,
    stops_search: bool,
    veto: bool,
    can_extend: bool,
    short_active: bool,
    extended: Option<LatePreview>,
    confirmed: Option<LatePreview>,
    world: Option<BlastRange>,
    outcome: Option<MatchOutcome>,
}

impl CachedBranch {
    fn extend(&mut self, end: u32, allied: bool, observe: bool) -> LatePreview {
        *self.extended.get_or_insert_with(|| {
            let world = self.world.as_mut().expect("forecast has not been finished");
            extend_branch(world, end, allied, observe)
        })
    }

    fn confirm(&mut self, end: u32, allied: bool) -> LatePreview {
        *self.confirmed.get_or_insert_with(|| {
            let world = self.world.as_mut().expect("forecast has not been finished");
            extend_branch(world, end, allied, false)
        })
    }
}

pub(super) fn select_batch(
    mut original: BlastRange,
    origin: &impl Fn() -> BlastRange,
    state: &RecordedDecision,
    settings: Settings<'_>,
    policies: &[Vec<i32>],
    pair_slots: &[Option<PairSlot<'_>>],
    contexts: &context::ByAction,
) -> Vec<(Option<Plan>, MatchOutcome, Work)> {
    let plans = state.contact_options();
    let geometry = if pair_slots.iter().flatten().copied().any(PairSlot::uses_geometry) {
        observe_pair_geometry(&original, state, &plans)
    } else {
        BTreeMap::new()
    };
    let start = original.tick;
    let at = |offset| state.frame.tick().saturating_add(offset).min(state.end);
    let end = at(settings.horizon);
    let score = |value| if settings.rounded_scores { round_metric(value) } else { value };
    let (control, baseline_quality) = if !plans.is_empty() && policies.iter().any(|weights| settings.active(weights)) {
        let (outcome, quality) = final_preview(&mut original, state, end, settings.calibration);
        (score(outcome.score), quality)
    } else {
        (0.0, 0.0)
    };
    let baseline_ticks = original.tick - start;
    let extension = settings.extension.map(at).filter(|&long| long > end && both_sides_armed(&original));
    let mut extended_control = None;
    let mut confirmed_control = None;
    let observe = settings.observes_long_confirm();
    let mut branches = BTreeMap::new();
    let decisions: Vec<_> = policies.iter().enumerate().map(|(index, weights)| {
        let mut work = Work::default();
        let mut best = None;
        let mut runner_up = None;
        let recheck = settings.extension.map(at).filter(|&long| long > end && settings.near_tie.contains(&index));
        let mut best_stops_search = false;
        let mut uncertain = Vec::new();
        if !plans.is_empty() && settings.active(weights) {
            work.baseline_ticks = baseline_ticks;
            let settings = Settings { ranker: Ranker::Static(weights), ..settings };
            let mut visit = |plan, prepared: Option<BlastRange>| {
                let branch = branches.entry(plan).or_insert_with(|| {
                    let mut world = prepared.or_else(|| apply_contact_plan(origin(), state, plan))?;
                    let start = world.tick;
                    let (preview, quality) = final_preview(&mut world, state, end, settings.calibration);
                    let gain = score(preview.score) - control;
                    let stops_search = settings.early_stop.is_some_and(|stop| stop.allows(gain, preview));
                    let veto = settings.calibration.is_some() && quality <= baseline_quality - CALIBRATION_MARGIN;
                    let can_extend = extension.is_some() && can_extend(gain, &world);
                    Some(CachedBranch { gain, ticks: world.tick - start, stops_search, veto, can_extend,
                                        short_active: preview.own_armed > 0 && preview.opp_armed > 0, extended: None,
                                        confirmed: None, world: Some(world), outcome: None })
                });
                let Some(branch) = branch else { return Visit::Reject; };
                work.final_ticks += branch.ticks;
                work.finalists += 1;
                if better_choice(branch.gain, plan, best) {
                    let previous = best.replace((branch.gain, plan));
                    if recheck.is_some() {
                        runner_up = previous;
                    }
                    best_stops_search = branch.stops_search;
                } else if recheck.is_some() && better_choice(branch.gain, plan, runner_up) {
                    runner_up = Some((branch.gain, plan));
                } else if best.is_none() && branch.can_extend {
                    uncertain.push(plan);
                }
                if best_stops_search && settings.early_stop.is_some_and(|stop| work.finalists as usize >= stop.min_finalists) {
                    Visit::Stop
                } else {
                    Visit::Accept
                }
            };
            if let Some(slot) = pair_slots.get(index).copied().flatten() {
                let shortlist = paired_shortlist(&plans, state, settings, contexts, origin, slot, &geometry);
                work.paired_slot = shortlist.last().map(|(plan, _)| contact_key(*plan)).filter(|key| key[0] == 4);
                for (plan, world) in shortlist {
                    visit(plan, Some(world));
                }
            } else if settings.uses_fixed_swap(weights) {
                let (shortlist, swap) = fixed_swap_shortlist(&plans, state, contexts, origin, weights);
                work.fixed_swap = swap;
                for (plan, world) in shortlist {
                    visit(plan, Some(world));
                }
            } else if settings.slate_prior.is_some() && weights.len() == SLATE_WIDTH {
                let slate = learned_slate(&plans, state, contexts, origin, weights, settings, index);
                work.slate = slate.iter().copied().map(contact_key).collect();
                for plan in slate {
                    assert!(!matches!(visit(plan, None), Visit::Reject), "replay accepted slate plan");
                }
            } else {
                visit_ranked(&plans, state, settings, contexts, |plan| visit(plan, None));
            }
        }
        if let Some((gain, mut plan)) = best {
            if let (Some(long), Some((second_gain, second))) = (recheck, runner_up) {
                if near_tie(gain, second_gain)
                    && [plan, second].iter().all(|key| branches[key].as_ref().is_some_and(|branch| branch.short_active))
                {
                    let [leader, other] = [plan, second].map(|key| {
                        branches.get_mut(&key).and_then(Option::as_mut).expect("near-tie forecast branch")
                            .extend(long, state.allied, observe)
                    });
                    work.recheck_ticks = leader.ticks + other.ticks;
                    work.final_ticks += work.recheck_ticks;
                    work.extended += 2;
                    if score(other.outcome.score) - score(leader.outcome.score) >= MIN_GAIN {
                        plan = second;
                    }
                }
            }
            let branch = branches[&plan].as_ref().expect("chosen short forecast branch");
            return ((!branch.veto).then_some(plan), work);
        }
        if let Some(long) = extension.filter(|_| !uncertain.is_empty()) {
            let control = *extended_control.get_or_insert_with(|| extend_branch(&mut original, long, state.allied, observe));
            work.baseline_ticks += control.ticks;
            for plan in uncertain {
                let branch = branches.get_mut(&plan).and_then(Option::as_mut).expect("ambiguous forecast branch");
                let extended = branch.extend(long, state.allied, observe);
                let gain = score(extended.outcome.score) - score(control.outcome.score);
                work.final_ticks += extended.ticks;
                work.extended += 1;
                if better_choice(gain, plan, best) {
                    best = Some((gain, plan));
                }
            }
            if let Some((_, plan)) = best {
                let horizon = at(CONFIRM_HORIZON);
                if horizon > long && settings.long_confirm_model(index).is_some() {
                    let branch = branches.get_mut(&plan).and_then(Option::as_mut).expect("selected extended branch");
                    if needs_confirmation(settings.long_confirm_model(index), plan, control, branch.extended.expect("extended branch")) {
                        let confirmed = *confirmed_control.get_or_insert_with(|| extend_branch(&mut original, horizon, state.allied, false));
                        if !finalize_confirmation(confirmed, branch.confirm(horizon, state.allied), &mut work) {
                            best = None;
                        }
                    }
                }
            }
        }
        (best.map(|(_, plan)| plan), work)
    }).collect();

    // Keep every selected world available until all policies have finished their searches.
    let mut original = Some(original);
    let mut baseline = None;
    decisions.into_iter().map(|(plan, work)| {
        if let Some(plan) = plan {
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
