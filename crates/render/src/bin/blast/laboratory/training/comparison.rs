use super::data::{Match, Run};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Metric {
    #[default]
    Score,
    Outcomes,
    Arrivals,
}

#[derive(Default)]
pub(super) enum Scope {
    #[default]
    Auto,
    All,
    Split(String),
}

impl Scope {
    pub fn selected<'a>(&'a self, available: &[&'a str]) -> Option<&'a str> {
        match self {
            Self::All => None,
            Self::Split(split) if available.contains(&split.as_str()) => Some(split),
            _ => available
                .iter()
                .copied()
                .find(|split| matches!(*split, "HOLDOUT" | "HOLDOUT_UNSEEN"))
                .or_else(|| available.first().copied()),
        }
    }
}

#[derive(Default)]
pub(super) struct Selection {
    pub picker: bool,
    pub picker_page: usize,
    pub metric: Metric,
    pub scope: Scope,
    pub detail: Option<CaseKey>,
    pub focus_side: Option<String>,
    pub source: Option<Source>,
    pub incomplete_only: bool,
}

pub(super) struct Source {
    pub side: String,
    pub column: usize,
}

impl Metric {
    pub(super) fn value(self, sample: Sample) -> Option<f64> {
        match self {
            Self::Score => Some(sample.score),
            Self::Outcomes => sample
                .outcome
                .filter(|value| (-1..=1).contains(value))
                .map(|value| 50. * (f64::from(value) + 1.)),
            Self::Arrivals => sample.arrivals,
        }
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CaseKey {
    pub split: String,
    pub scenario: String,
    pub opponent: String,
}

impl From<&Match> for CaseKey {
    fn from(record: &Match) -> Self {
        Self {
            split: record.split.clone(),
            scenario: record.arena.clone(),
            opponent: record.opponent.clone(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub score: f64,
    pub outcome: Option<i8>,
    pub arrivals: Option<f64>,
}

#[derive(Clone, Copy)]
pub(super) struct MatchLocation {
    step: u32,
    index: usize,
}

impl MatchLocation {
    pub fn record(self, run: &Run) -> Option<&Match> {
        run.generations
            .get(&(String::from("verify"), self.step))?
            .matches
            .get(self.index)
    }
}

#[derive(Clone, Copy, Default)]
pub(super) enum Observation {
    #[default]
    Missing,
    Incomplete,
    Ambiguous,
    Failed(MatchLocation),
    Measured(Sample, Option<MatchLocation>),
}

impl Observation {
    fn record(&mut self, observation: Self) {
        *self = if matches!(self, Self::Missing) {
            observation
        } else {
            Self::Ambiguous
        };
    }

    pub fn value(self, metric: Metric) -> Option<f64> {
        match self {
            Self::Measured(sample, _) => metric.value(sample),
            _ => None,
        }
    }

    pub fn source(self) -> Option<MatchLocation> {
        match self {
            Self::Failed(source) | Self::Measured(_, Some(source)) => Some(source),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Case {
    pub sides: BTreeMap<String, [Observation; 2]>,
}

#[derive(Default)]
pub(super) struct Paired {
    pub count: usize,
    sums: [f64; 2],
}

impl Paired {
    pub fn means(&self) -> Option<[f64; 2]> {
        (self.count > 0).then(|| self.sums.map(|value| value / self.count as f64))
    }

    pub fn delta(&self) -> Option<f64> {
        self.means().map(|[a, b]| a - b)
    }

    fn add(&mut self, metric: Metric, pair: [Observation; 2]) {
        if let [Some(a), Some(b)] = pair.map(|value| value.value(metric)) {
            self.count += 1;
            self.sums[0] += a;
            self.sums[1] += b;
        }
    }
}

impl Case {
    pub fn summary(&self, metric: Metric) -> Paired {
        let mut summary = Paired::default();
        for pair in self.sides.values() {
            summary.add(metric, *pair);
        }
        summary
    }
}

pub(super) type Cases = BTreeMap<CaseKey, Case>;

pub(super) fn summarize<'a>(cases: impl Iterator<Item = &'a Case>, metric: Metric) -> Paired {
    let mut summary = Paired::default();
    for case in cases {
        for pair in case.sides.values() {
            summary.add(metric, *pair);
        }
    }
    summary
}

pub(super) fn cases(a: &Run, b: &Run, trainer: &str) -> Cases {
    let mut result = Cases::new();
    for (column, run) in [a, b].into_iter().enumerate() {
        if trainer == "battle" {
            for ((_, step), generation) in run
                .generations
                .iter()
                .filter(|((stage, _), _)| stage == "verify")
            {
                for (index, record) in generation.matches.iter().enumerate() {
                    let case = result
                        .entry(CaseKey::from(record))
                        .or_default();
                    let location = MatchLocation { step: *step, index };
                    let sample = if record.details.as_ref().is_some_and(|detail| detail.failed) {
                        Observation::Failed(location)
                    } else {
                        Observation::Measured(
                            Sample {
                                score: record.score,
                                outcome: Some(record.outcome),
                                arrivals: None,
                            },
                            Some(location),
                        )
                    };
                    case.sides.entry(record.side.clone()).or_default()[column].record(sample);
                }
            }
        } else {
            let score_key = match trainer {
                "walking" => "ml_score",
                "navigation" => "v5_score",
                _ => continue,
            };
            for (_, _, id, split, values) in run
                .evaluations
                .iter()
                .filter(|(stage, ..)| stage == "verify")
            {
                let case = result
                    .entry(CaseKey {
                        split: split.clone(),
                        scenario: id.clone(),
                        opponent: String::new(),
                    })
                    .or_default();
                let sample = values
                    .get(score_key)
                    .map_or(Observation::Incomplete, |&score| {
                        Observation::Measured(
                            Sample {
                                score,
                                outcome: None,
                                arrivals: values.get("v5_reach").copied(),
                            },
                            None,
                        )
                    });
                case.sides.entry(String::new()).or_default()[column].record(sample);
            }
        }
    }
    result
}

pub(super) fn splits(cases: &Cases) -> Vec<&str> {
    cases
        .keys()
        .map(|key| key.split.as_str())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub(super) fn rows<'a>(
    cases: &'a Cases,
    split: Option<&str>,
    metric: Metric,
    incomplete_only: bool,
) -> Vec<(&'a CaseKey, &'a Case, Paired)> {
    let mut rows: Vec<_> = cases
        .iter()
        .filter(|(key, _)| split.is_none_or(|split| key.split == split))
        .map(|(key, case)| (key, case, case.summary(metric)))
        .filter(|(_, case, summary)| !incomplete_only || summary.count < case.sides.len())
        .collect();
    rows.sort_by(|(a, _, av), (b, _, bv)| {
        let magnitude = |value: &Paired| value.delta().map_or(-1., f64::abs);
        magnitude(bv)
            .total_cmp(&magnitude(av))
            .then_with(|| a.cmp(b))
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(events: &[&str]) -> Run {
        let mut run = Run::default();
        for event in events {
            run.add(serde_json::from_str(event).unwrap());
        }
        run
    }

    #[test]
    fn training_comparison_uses_identical_arena_side_split_and_opponent() {
        let a = run(&[
            r#"{"type":"match","stage":"league","step":1,"id":"candidate","arena":"ridge","side":"Allied","opponent":"Rules","outcome":1,"score":999}"#,
            r#"{"type":"match","stage":"verify","step":2,"id":"A","split":"HOLDOUT","arena":"ridge","side":"Allied","opponent":"Rules","outcome":1,"score":110}"#,
            r#"{"type":"match","stage":"verify","step":2,"id":"A","split":"HOLDOUT","arena":"ridge","side":"Enemy","opponent":"Rules","outcome":0,"score":90}"#,
        ]);
        let b = run(&[
            r#"{"type":"match","stage":"verify","step":1,"id":"B","split":"TRAIN","arena":"ridge","side":"Allied","opponent":"Rules","outcome":0,"score":500}"#,
            r#"{"type":"match","stage":"verify","step":2,"id":"B","split":"HOLDOUT","arena":"ridge","side":"Allied","opponent":"Rules","outcome":0,"score":10}"#,
            r#"{"type":"match","stage":"verify","step":2,"id":"B","split":"HOLDOUT","arena":"ridge","side":"Enemy","opponent":"Champion","outcome":1,"score":90}"#,
            r#"{"type":"match","stage":"verify","step":2,"id":"B","split":"HOLDOUT","arena":"ridge","side":"Enemy","opponent":"Rules","outcome":-1,"score":-600,"details":{"alive":[0,3],"damage":[1,0],"failed":true}}"#,
        ]);
        let cases = cases(&a, &b, "battle");
        let summary = summarize(cases.values(), Metric::Score);
        assert_eq!(summary.count, 1);
        assert_eq!(summary.means(), Some([110., 10.]));
        assert_eq!(
            summarize(cases.values(), Metric::Outcomes).delta(),
            Some(50.)
        );
        let rows = rows(&cases, Some("HOLDOUT"), Metric::Score, false);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].1.sides.len(), 2);
        let failed = rows[0].1.sides["Enemy"][1];
        assert!(matches!(failed, Observation::Failed(_)));
        assert_eq!(failed.source().unwrap().record(&b).unwrap().score, -600.);
        assert_eq!(rows[1].2.count, 0);
    }

    #[test]
    fn training_comparison_reads_final_walking_and_navigation_measurements() {
        let a = run(&[
            r#"{"type":"evaluation","stage":"verify","step":1,"id":"bridge","split":"HOLDOUT","values":{"base_score":99,"v4_score":99,"v5_score":40,"v5_reach":3,"ml_score":5}}"#,
        ]);
        let b = run(&[
            r#"{"type":"evaluation","stage":"verify","step":99,"id":"bridge","split":"HOLDOUT","values":{"base_score":20,"v4_score":20,"v5_score":50,"v5_reach":2,"ml_score":2}}"#,
        ]);
        let nav = cases(&a, &b, "navigation");
        assert_eq!(summarize(nav.values(), Metric::Score).delta(), Some(-10.));
        assert_eq!(summarize(nav.values(), Metric::Arrivals).delta(), Some(1.));
        assert_eq!(
            summarize(cases(&a, &b, "walking").values(), Metric::Score).delta(),
            Some(3.)
        );
        assert_eq!(
            Scope::Auto.selected(&["EYES", "HOLDOUT_UNSEEN"]),
            Some("HOLDOUT_UNSEEN")
        );
    }

    #[test]
    fn training_comparison_keeps_unmatched_and_duplicate_cases_out_of_deltas() {
        let bridge = r#"{"type":"evaluation","stage":"verify","step":1,"id":"bridge","split":"HOLDOUT","values":{"v5_score":50}}"#;
        let ridge = r#"{"type":"evaluation","stage":"verify","step":2,"id":"ridge","split":"HOLDOUT","values":{"v5_score":20}}"#;
        let a = run(&[bridge, bridge, ridge]);
        let b = run(&[bridge]);
        let cases = cases(&a, &b, "navigation");
        assert_eq!(summarize(cases.values(), Metric::Score).count, 0);
        let incomplete = rows(&cases, Some("HOLDOUT"), Metric::Score, true);
        assert_eq!(incomplete.len(), 2);
        assert!(matches!(
            incomplete[0].1.sides[""][0],
            Observation::Ambiguous
        ));
        assert!(matches!(incomplete[1].1.sides[""][1], Observation::Missing));
    }
}
