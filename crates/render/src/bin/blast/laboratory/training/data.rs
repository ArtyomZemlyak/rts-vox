use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Deserialize)]
pub(super) struct Trainer {
    pub id: String,
    pub name: String,
    pub description: String,
    pub budget_limits: BTreeMap<String, BudgetLimit>,
    pub quick: Profile,
    pub full: Profile,
    #[serde(default)]
    pub options: Vec<Parameter>,
    #[serde(default)]
    pub rules: Vec<Rule>,
}

#[derive(Deserialize)]
pub(super) struct BudgetLimit {
    pub min: u32,
    pub max: u32,
    pub step: u32,
    pub tier: Tier,
    pub group: Group,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Tier {
    Basic,
    Advanced,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Group {
    Examples,
    Selection,
    Arenas,
    System,
}

impl Group {
    pub const ORDER: [Self; 4] = [Self::Examples, Self::Selection, Self::Arenas, Self::System];
}

#[derive(Deserialize)]
pub(super) struct Rule {
    #[serde(default)]
    pub when: BTreeMap<String, RuleMatch>,
    #[serde(default)]
    pub require: Vec<String>,
    #[serde(default)]
    pub require_zero: Vec<String>,
    pub message: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum RuleMatch {
    Predicate {
        present: Option<bool>,
        not: Option<Value>,
    },
    Any(Vec<Value>),
    Exact(Value),
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub(super) enum Value {
    Bool(bool),
    Integer(i64),
    Number(f64),
    Text(String),
    List(Vec<String>),
}

impl Value {
    pub fn argument(&self) -> String {
        match self {
            Self::Bool(value) => value.to_string(),
            Self::Integer(value) => value.to_string(),
            Self::Number(value) => value.to_string(),
            Self::Text(value) => value.clone(),
            Self::List(items) => serde_json::to_string(items).unwrap_or_default(),
        }
    }

    pub fn display(&self) -> String {
        match self {
            Self::Number(value) => {
                let text = format!("{value:.8}");
                text.trim_end_matches('0').trim_end_matches('.').to_owned()
            }
            Self::List(items) => items.join(", "),
            _ => self.argument(),
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Integer(value) => Some(*value as f64),
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }

    pub fn is_present(&self) -> bool {
        match self {
            Self::Bool(value) => *value,
            Self::Text(value) => !value.is_empty(),
            Self::List(items) => !items.is_empty(),
            Self::Integer(_) | Self::Number(_) => true,
        }
    }

    pub fn is_zero(&self) -> bool {
        match self {
            Self::Bool(value) => !*value,
            Self::Integer(value) => *value == 0,
            Self::Number(value) => *value == 0.0,
            Self::Text(value) => value.is_empty(),
            Self::List(items) => items.is_empty(),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Parameter {
    pub id: String,
    pub tier: Tier,
    pub group: Group,
    pub label: String,
    pub description: String,
    pub kind: String,
    pub default: Option<Value>,
    #[serde(default)]
    pub profiles: BTreeMap<String, Value>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default)]
    pub choice_labels: BTreeMap<String, String>,
}

impl Parameter {
    pub fn default_for(&self, profile: &str) -> Option<Value> {
        self.profiles
            .get(profile)
            .or(self.default.as_ref())
            .cloned()
    }
}

#[derive(Deserialize)]
pub(super) struct Profile {
    pub epochs: u32,
    pub generations: Vec<u32>,
    pub population: u32,
}

pub(super) fn catalog() -> Vec<Trainer> {
    serde_json::from_str(include_str!(
        "../../../../../../../scripts/ml_lab_catalog.json"
    ))
    .expect("valid shared training catalog")
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
pub(super) struct Manifest {
    pub schema: u32,
    pub trainer: String,
    pub profile: String,
    pub started_at: String,
    pub seed: u64,
    pub threads: u8,
    pub python: String,
    #[serde(default)]
    pub packages: BTreeMap<String, String>,
    #[serde(default)]
    pub base_sha256: Option<String>,
    #[serde(default)]
    pub worker_sha256: Option<String>,
    #[serde(default)]
    pub parameters: RunParameters,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub(super) struct RunParameters {
    pub watch_every: Option<i64>,
    pub continuous_live: Option<bool>,
    pub engine_courses: Option<bool>,
    pub rl_live_commands: Option<bool>,
    pub learning_method: Option<String>,
    pub starting_route_policy: Option<String>,
    pub seeded_courses: Option<bool>,
    pub mirrored_courses: Option<bool>,
    pub algorithm: Option<String>,
    pub decision_ticks: Option<u32>,
    #[serde(default)]
    pub watch_seeds: Vec<u64>,
    #[serde(default)]
    pub tactics: Vec<TacticTitle>,
}

impl RunParameters {
    fn merge(&mut self, other: Self) {
        if other.watch_every.is_some() {
            self.watch_every = other.watch_every;
        }
        if other.continuous_live.is_some() {
            self.continuous_live = other.continuous_live;
        }
        if other.engine_courses.is_some() {
            self.engine_courses = other.engine_courses;
        }
        if other.rl_live_commands.is_some() {
            self.rl_live_commands = other.rl_live_commands;
        }
        if other.learning_method.is_some() {
            self.learning_method = other.learning_method;
        }
        if other.starting_route_policy.is_some() {
            self.starting_route_policy = other.starting_route_policy;
        }
        if other.seeded_courses.is_some() {
            self.seeded_courses = other.seeded_courses;
        }
        if other.mirrored_courses.is_some() {
            self.mirrored_courses = other.mirrored_courses;
        }
        if other.algorithm.is_some() {
            self.algorithm = other.algorithm;
        }
        if other.decision_ticks.is_some() {
            self.decision_ticks = other.decision_ticks;
        }
        if !other.watch_seeds.is_empty() {
            self.watch_seeds = other.watch_seeds;
        }
        if !other.tactics.is_empty() {
            self.tactics = other.tactics;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(super) struct TacticTitle {
    pub title: String,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Entry {
    pub path: PathBuf,
    pub manifest: Manifest,
}

pub(super) type Values = BTreeMap<String, f64>;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Event {
    Stage {
        stage: String,
        label: String,
        total: u32,
        time: Option<f64>,
        preview: Option<StagePreview>,
        #[serde(default)]
        continuous_live: bool,
    },
    Metric {
        stage: String,
        step: u32,
        values: Values,
        time: Option<f64>,
    },
    Generation {
        stage: String,
        step: u32,
        count: usize,
        objective: String,
    },
    MatchPlan {
        stage: String,
        step: u32,
        count: usize,
    },
    Candidate {
        stage: String,
        step: u32,
        id: String,
        rank: usize,
        score: f64,
        #[serde(default)]
        values: Values,
        #[serde(default)]
        parent: Option<String>,
    },
    Match {
        stage: String,
        step: u32,
        id: String,
        arena: String,
        side: String,
        opponent: String,
        outcome: i8,
        score: f64,
        #[serde(default)]
        split: String,
        #[serde(default)]
        details: Option<MatchDetail>,
        #[serde(default)]
        forecast: Option<ForecastWork>,
    },
    Evaluation {
        stage: String,
        step: u32,
        id: String,
        split: String,
        values: Values,
    },
    CourseProgress {
        step: u32,
        is_final: bool,
        weights: String,
        courses: Vec<CourseScore>,
    },
    CourseComparison {
        reference: String,
        courses: Vec<ComparedCourse>,
    },
    Artifact {
        path: PathBuf,
        label: String,
        stage: String,
        step: u32,
        kind: String,
    },
    Attempt {
        tape: PathBuf,
        label: String,
        stage: String,
        generation: u32,
        kind: String,
        #[serde(flatten)]
        metadata: AttemptMetadata,
    },
    #[serde(alias = "live_battle")]
    LiveAttempt {
        ordinal: usize,
        tape: Option<PathBuf>,
        label: String,
        tick: u32,
        end_hash: Option<u64>,
        commands: Option<Vec<u8>>,
        tactic_switches: Option<Vec<[u32; 3]>>,
        reward: Option<f64>,
        walking_decisions: Option<Vec<WalkingDecision>>,
        walking_goal: Option<[i32; 2]>,
        walking_progress: Option<WalkingProgress>,
        battle_progress: Option<BattleProgress>,
        opening_choice: Option<OpeningChoice>,
        tactical_decisions: Option<Vec<TacticalDecision>>,
        #[serde(default)]
        stage: String,
        #[serde(default)]
        step: u32,
        split: Option<String>,
        side: Option<String>,
        opponent: Option<String>,
        candidate: Option<String>,
        variant: Option<[usize; 2]>,
    },
    WalkingTrial {
        #[serde(flatten)]
        reading: WalkingTrial,
    },
    BattleTrial {
        #[serde(flatten)]
        reading: BattleTrial,
    },
    League {
        stage: String,
        step: u32,
        opponents: Vec<String>,
    },
    Gate {
        stage: String,
        passed: bool,
        message: String,
    },
    Status {
        status: String,
        message: String,
    },
    #[serde(other)]
    Other,
}

pub(super) struct Stage {
    pub id: String,
    pub label: String,
    pub total: u32,
    pub progress: u32,
    pub preview: Option<StagePreview>,
    pub continuous_live: bool,
    started_at: Option<f64>,
    observed_at: Option<f64>,
    pub series: BTreeMap<String, Vec<(u32, f64)>>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum StagePreview {
    Live,
    Recordings,
    Leaders,
    Reports,
    CourseChecks,
    FinalCourseChecks,
    ArenaChecks,
    Disabled,
    #[serde(other)]
    Unknown,
}

impl Stage {
    pub fn eta(&self) -> Option<Duration> {
        if self.progress < 2 || self.progress >= self.total {
            return None;
        }
        let elapsed = self.observed_at? - self.started_at?;
        let remaining = elapsed * f64::from(self.total - self.progress) / f64::from(self.progress);
        Duration::try_from_secs_f64(remaining).ok().filter(|eta| !eta.is_zero())
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(super) struct AttemptMetadata {
    pub ordinal: Option<usize>,
    pub candidate: Option<String>,
    pub score: Option<f64>,
    pub split: Option<String>,
    pub outcome: Option<i8>,
    #[serde(default)]
    pub leader: bool,
    pub sha256: String,
    pub weights: Option<String>,
    pub course: Option<usize>,
    pub side: Option<String>,
    pub variant: Option<[usize; 2]>,
    pub arena: Option<String>,
    pub walking_decisions: Option<Vec<WalkingDecision>>,
    pub walking_goal: Option<[i32; 2]>,
    pub opening_choice: Option<OpeningChoice>,
    pub tactical_decisions: Option<Vec<TacticalDecision>>,
    pub tactic_probe_tick: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(in super::super) struct OpeningChoice {
    pub tactic: String,
    pub reason: OpeningReason,
    pub opponent: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(in super::super) enum OpeningReason {
    Model,
    Exploration,
    Control,
    #[serde(other)]
    Unknown,
}

fn valid_opening_choice(choice: &OpeningChoice) -> bool {
    choice.reason != OpeningReason::Unknown && [&choice.tactic, &choice.opponent].into_iter().all(|title| {
        !title.trim().is_empty() && title.chars().count() <= 64 && !title.chars().any(char::is_control)
    })
}

/// Simulation tick, selected tactic, and sampling probability in basis points for training.
pub(in super::super) type TacticalDecision = (u32, u32, Option<u16>);

fn valid_tactical_decisions(decisions: &[TacticalDecision]) -> bool {
    use sim_core::range_replay::{MAX_TACTIC_PACKS, MAX_TACTIC_SWITCHES};
    decisions.len() <= MAX_TACTIC_SWITCHES
        && decisions.windows(2).all(|pair| pair[0].0 < pair[1].0)
        && decisions.iter().all(|&(_, action, probability)| {
            (action as usize) < MAX_TACTIC_PACKS && probability.is_none_or(|value| value <= 10_000)
        })
}

pub(super) type WalkingDecision = (u32, WalkingReason);

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum WalkingReason {
    Starting,
    Progress,
    Exploration,
    Learned,
    Route,
    Paired,
    Rules,
    #[serde(other)]
    Unknown,
}

pub(super) fn valid_walking_decisions(decisions: &[WalkingDecision]) -> bool {
    decisions.len() <= 128 && decisions.first().is_none_or(|(tick, _)| *tick == 0)
        && decisions.windows(2).all(|pair| pair[0].0 < pair[1].0)
}

#[derive(Deserialize)]
pub(super) struct CourseScore {
    id: usize,
    label: String,
    holdout: bool,
    score: f64,
}

pub(super) struct CourseSeries {
    pub label: String,
    pub holdout: bool,
    pub points: BTreeMap<u32, CoursePoint>,
}

pub(super) struct CoursePoint {
    pub score: f64,
    pub weights: String,
    pub is_final: bool,
}

#[derive(Clone, Copy, Deserialize)]
pub(super) struct CourseOutcome {
    pub arrived: bool,
    pub score: f64,
}

#[derive(Deserialize)]
pub(super) struct ComparedCourse {
    id: usize,
    rules: CourseOutcome,
    candidate: CourseOutcome,
    reference: CourseOutcome,
}

impl ComparedCourse {
    pub fn outcomes(&self) -> [CourseOutcome; 3] {
        [self.rules, self.candidate, self.reference]
    }
}

pub(super) struct CourseComparison {
    pub reference: String,
    pub courses: BTreeMap<usize, ComparedCourse>,
}

impl CourseComparison {
    pub fn finishes(&self) -> [usize; 3] {
        let mut finishes = [0; 3];
        for course in self.courses.values() {
            for (count, outcome) in finishes.iter_mut().zip(course.outcomes()) {
                *count += usize::from(outcome.arrived);
            }
        }
        finishes
    }
}

#[derive(Default)]
pub(super) struct Generation {
    pub expected: usize,
    pub objective: String,
    pub candidates: Vec<Candidate>,
    pub matches: Vec<Match>,
    pub planned_matches: Option<usize>,
}

pub(super) struct Candidate {
    pub id: String,
    pub rank: usize,
    pub score: f64,
    pub values: Values,
    pub parent: Option<String>,
}

pub(super) struct Match {
    pub id: String,
    pub arena: String,
    pub side: String,
    pub opponent: String,
    pub outcome: i8,
    pub score: f64,
    pub split: String,
    pub details: Option<MatchDetail>,
    pub forecast: Option<ForecastWork>,
}

#[derive(Clone, Copy, Deserialize)]
pub(super) struct ForecastWork {
    pub ticks: u32,
    pub branches: u8,
}

#[derive(Deserialize)]
pub(super) struct MatchDetail {
    pub alive: [i32; 2],
    pub armed: Option<[i32; 2]>,
    pub damage: [f64; 2],
    pub score_parts: Option<[f64; 4]>,
    #[serde(default)]
    pub failed: bool,
}

#[derive(Default)]
pub(super) struct Run {
    pub path: PathBuf,
    pub manifest: Option<Manifest>,
    pub cursor: JournalCursor,
    pub caught_up: bool,
    pub activity: Activity,
    pub stages: Vec<Stage>,
    pub active_stage: String,
    pub generations: BTreeMap<(String, u32), Generation>,
    pub evaluations: Vec<(String, u32, String, String, Values)>,
    pub courses: BTreeMap<usize, CourseSeries>,
    pub course_comparison: Option<CourseComparison>,
    pub artifacts: Vec<(PathBuf, String, String, u32, String)>,
    pub attempts: BTreeMap<PathBuf, AttemptMetadata>,
    pub live_attempts: BTreeMap<usize, LiveAttempt>,
    pub walking_trial: Option<WalkingTrial>,
    pub battle_trial: Option<BattleTrial>,
    pub checkpoints: BTreeMap<PathBuf, PathBuf>,
    pub attempt_floor: Option<usize>,
    pub leagues: Vec<(String, u32, Vec<String>)>,
    pub gates: Vec<(String, bool, String)>,
    pub status: Option<(String, String)>,
    pub log: Vec<String>,
    pub error: Option<String>,
}

pub(super) struct LiveAttempt {
    pub path: PathBuf,
    pub label: String,
    pub tick: u32,
    pub end_hash: Option<u64>,
    pub commands: Option<Vec<u8>>,
    pub tactic_switches: Option<Vec<[u32; 3]>>,
    pub reward: Option<f64>,
    pub walking_decisions: Vec<WalkingDecision>,
    pub walking_goal: Option<[i32; 2]>,
    pub walking_progress: Option<WalkingProgress>,
    pub battle_progress: Option<BattleProgress>,
    pub opening_choice: Option<OpeningChoice>,
    pub tactical_decisions: Vec<TacticalDecision>,
    pub stage: String,
    pub step: u32,
    pub split: Option<String>,
    pub side: Option<String>,
    pub opponent: Option<String>,
    pub candidate: Option<String>,
    pub variant: Option<[usize; 2]>,
}

#[derive(Clone, Copy, Deserialize)]
pub(super) struct WalkingProgress {
    pub elapsed: u32,
    pub remaining: f64,
}

impl WalkingProgress {
    fn valid(self) -> bool {
        self.remaining.is_finite() && self.remaining >= 0.0
    }
}

#[derive(Deserialize)]
pub(super) struct WalkingTrial {
    ordinal: usize,
    label: String,
    walking_progress: WalkingProgress,
    reward: Option<f64>,
}

pub(super) struct WalkingReading<'a> {
    pub ordinal: usize,
    pub label: &'a str,
    pub progress: WalkingProgress,
    pub reward: Option<f64>,
    pub broadcast: bool,
}

#[derive(Clone, Copy, Deserialize)]
pub(super) struct BattleProgress {
    pub alive: [u32; 2],
    pub armed: [u32; 2],
    pub damage: [f64; 2],
}

#[derive(Deserialize)]
pub(super) struct BattleTrial {
    ordinal: usize,
    step: u32,
    label: String,
    tick: u32,
    opponent: Option<String>,
    battle_progress: Option<BattleProgress>,
    finished: bool,
}

pub(super) struct BattleReading<'a> {
    pub ordinal: usize,
    pub step: u32,
    pub label: &'a str,
    pub tick: u32,
    pub opponent: Option<&'a str>,
    pub progress: BattleProgress,
    pub broadcast: bool,
}

impl BattleProgress {
    fn valid(self) -> bool {
        self.armed.iter().zip(self.alive).all(|(&armed, alive)| armed <= alive)
            && self.damage.iter().all(|damage| (0.0..=1.0).contains(damage))
    }
}

pub(super) fn walking_live_stage(stage: &str) -> bool {
    matches!(stage, "rl_walk" | "rl_verify")
}

impl Run {
    pub fn live_battle_verification(&self) -> bool {
        self.continuous_battle_stage("seeded_verify")
    }

    fn continuous_battle_stage(&self, id: &str) -> bool {
        self.stages.iter().any(|stage| {
            stage.id == id && matches!(stage.preview, Some(StagePreview::Live)) && stage.continuous_live
        })
    }

    pub fn active_walking_attempt(&self) -> Option<WalkingReading<'_>> {
        if !walking_live_stage(&self.active_stage) || self.status.is_some() || self.activity == Activity::Stale {
            return None;
        }
        let latest_broadcast = self.live_attempts.last_key_value()
            .filter(|(_, attempt)| attempt.stage == self.active_stage);
        if let Some(trial) = self.walking_trial.as_ref().filter(|trial| {
            self.active_stage == "rl_walk" && latest_broadcast.is_none_or(|(&ordinal, _)| trial.ordinal > ordinal)
        }) {
            let completed = self.stages.iter().find(|stage| stage.id == "rl_walk")?.progress as usize;
            return (trial.ordinal > completed).then_some(WalkingReading {
                ordinal: trial.ordinal, label: &trial.label, progress: trial.walking_progress,
                reward: trial.reward, broadcast: false,
            });
        }
        let (&ordinal, attempt) = latest_broadcast.filter(|(_, attempt)| attempt.end_hash.is_none())?;
        Some(WalkingReading {
            ordinal: if self.active_stage == "rl_verify" { attempt.step as usize } else { ordinal },
            label: &attempt.label, progress: attempt.walking_progress?,
            reward: attempt.reward, broadcast: true,
        })
    }

    pub fn active_battle_attempt(&self) -> Option<BattleReading<'_>> {
        if self.status.is_some() || self.activity == Activity::Stale {
            return None;
        }
        let broadcast = self.live_attempts.last_key_value().filter(|(_, attempt)| attempt.stage == self.active_stage);
        if self.active_stage == "rl_battle" {
            if let Some(trial) = self.battle_trial.as_ref().filter(|trial| {
                broadcast.is_none_or(|(&ordinal, _)| trial.ordinal > ordinal)
            }) {
                return Some(BattleReading {
                    ordinal: trial.ordinal, step: trial.step, label: &trial.label, tick: trial.tick,
                    opponent: trial.opponent.as_deref(),
                    progress: trial.battle_progress.filter(|_| !trial.finished)?, broadcast: false,
                });
            }
        }
        let (&ordinal, attempt) = broadcast.filter(|(_, attempt)| attempt.end_hash.is_none())?;
        Some(BattleReading {
            ordinal, step: attempt.step, label: &attempt.label, tick: attempt.tick,
            opponent: attempt.opponent.as_deref(), progress: attempt.battle_progress?, broadcast: true,
        })
    }

    pub fn active_generation(&self) -> Option<(u32, &Generation)> {
        let stage = &self.active_stage;
        self.generations
            .range((stage.clone(), 0)..=(stage.clone(), u32::MAX))
            .next_back()
            .map(|((_, step), generation)| (*step, generation))
    }

    pub fn retains_attempt(&self, path: &Path) -> bool {
        self.attempt_floor
            .zip(super::attempt_ordinal(path))
            .is_none_or(|(floor, ordinal)| ordinal == 1 || ordinal >= floor)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct JournalCursor {
    offset: u64,
    tail: [u8; 32],
    skipping: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Activity {
    #[default]
    Unknown,
    Recent,
    Stale,
}

impl Run {
    fn stage(&mut self, id: String) -> &mut Stage {
        let index = self
            .stages
            .iter()
            .position(|stage| stage.id == id)
            .unwrap_or_else(|| {
                self.stages.push(Stage {
                    label: id.clone(),
                    id,
                    total: 0,
                    progress: 0,
                    preview: None,
                    continuous_live: false,
                    started_at: None,
                    observed_at: None,
                    series: BTreeMap::new(),
                });
                self.stages.len() - 1
            });
        &mut self.stages[index]
    }

    pub fn add(&mut self, event: Event) {
        match event {
            Event::Stage {
                stage,
                label,
                total,
                time,
                preview,
                continuous_live,
            } => {
                self.active_stage.clone_from(&stage);
                let entry = self.stage(stage);
                entry.label = label;
                entry.total = total;
                entry.started_at = time;
                entry.preview = preview;
                entry.continuous_live = continuous_live;
            }
            Event::Metric {
                stage,
                step,
                values,
                time,
            } => {
                let entry = self.stage(stage);
                if step > entry.progress {
                    entry.progress = step;
                    entry.observed_at = time;
                }
                for (name, value) in values {
                    let series = entry.series.entry(name).or_default();
                    if let Some(last) = series.last_mut().filter(|last| last.0 == step) {
                        last.1 = value;
                    } else {
                        series.push((step, value));
                    }
                }
            }
            Event::Generation {
                stage,
                step,
                count,
                objective,
            } => {
                let generation = self.generations.entry((stage, step)).or_default();
                generation.expected = count;
                generation.objective = objective;
            }
            Event::MatchPlan { stage, step, count } => {
                let generation = self.generations.entry((stage, step)).or_default();
                generation.planned_matches = Some(generation.matches.len().saturating_add(count));
            }
            Event::Candidate {
                stage,
                step,
                id,
                rank,
                score,
                values,
                parent,
            } => {
                self.generations
                    .entry((stage, step))
                    .or_default()
                    .candidates
                    .push(Candidate {
                        id,
                        rank,
                        score,
                        values,
                        parent,
                    });
            }
            Event::Match {
                stage,
                step,
                id,
                arena,
                side,
                opponent,
                outcome,
                score,
                split,
                details,
                forecast,
            } => {
                self.generations
                    .entry((stage, step))
                    .or_default()
                    .matches
                    .push(Match {
                        id,
                        arena,
                        side,
                        opponent,
                        outcome,
                        score,
                        split,
                        details,
                        forecast: forecast.filter(|work| work.branches <= 4),
                    });
            }
            Event::Evaluation {
                stage,
                step,
                id,
                split,
                values,
            } => self.evaluations.push((stage, step, id, split, values)),
            Event::CourseProgress { step, is_final, weights, courses } => {
                for course in courses {
                    let series = self.courses.entry(course.id).or_insert_with(|| CourseSeries {
                        label: course.label,
                        holdout: course.holdout,
                        points: BTreeMap::new(),
                    });
                    series.points.insert(step, CoursePoint {
                        score: course.score,
                        weights: weights.clone(),
                        is_final,
                    });
                }
            }
            Event::CourseComparison { reference, courses } => {
                let reference = reference.trim();
                if reference.is_empty() || reference.chars().count() > 32
                    || reference.chars().any(char::is_control) || courses.is_empty()
                {
                    return;
                }
                let mut paired = BTreeMap::new();
                for course in courses {
                    if !self.courses.get(&course.id).is_some_and(|series| series.holdout)
                        || course.outcomes().iter().any(|outcome| !outcome.score.is_finite())
                        || paired.insert(course.id, course).is_some()
                    {
                        return;
                    }
                }
                self.course_comparison = Some(CourseComparison { reference: reference.to_owned(), courses: paired });
            }
            Event::Artifact {
                path,
                label,
                stage,
                step,
                kind,
            } => {
                if !self.attempts.contains_key(&path) && path
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
                {
                    self.artifacts.push((path, label, stage, step, kind));
                }
            }
            Event::Attempt { tape, label, stage, generation, kind, mut metadata } => {
                if tape.extension().is_some_and(|ext| ext == "rtsr")
                    && tape.components().all(|part| matches!(part, std::path::Component::Normal(_)))
                    && !self.attempts.contains_key(&tape)
                {
                    metadata.walking_decisions = metadata.walking_decisions.filter(|decisions| {
                        matches!(stage.as_str(), "rl_walk" | "rl_verify") && valid_walking_decisions(decisions)
                    });
                    metadata.opening_choice = metadata.opening_choice.filter(|choice| {
                        matches!(stage.as_str(), "rl_battle" | "seeded_verify") && valid_opening_choice(choice)
                    });
                    let tactical_verification = stage == "seeded_verify" && self.live_battle_verification()
                        && metadata.candidate.as_deref() == Some("candidate");
                    metadata.tactical_decisions = metadata.tactical_decisions.filter(|choices| {
                        (stage == "rl_battle" || tactical_verification) && valid_tactical_decisions(choices)
                            && choices.iter().all(|choice| choice.2.is_some() != tactical_verification)
                    });
                    self.artifacts.push((tape.clone(), label, stage, generation, kind));
                    self.attempts.insert(tape, metadata);
                }
            }
            Event::League {
                stage,
                step,
                opponents,
            } => self.leagues.push((stage, step, opponents)),
            Event::WalkingTrial { reading } => {
                if self.active_stage == "rl_walk" && reading.ordinal > 0 && reading.walking_progress.valid()
                    && self.walking_trial.as_ref().is_none_or(|previous| {
                        reading.ordinal > previous.ordinal || reading.ordinal == previous.ordinal
                            && reading.walking_progress.elapsed >= previous.walking_progress.elapsed
                    })
                {
                    self.walking_trial = Some(reading);
                }
            }
            Event::BattleTrial { reading } => {
                if self.active_stage == "rl_battle" && reading.ordinal > 0
                    && (reading.finished || reading.battle_progress.is_some_and(BattleProgress::valid))
                    && self.battle_trial.as_ref().is_none_or(|previous| {
                        reading.ordinal > previous.ordinal || reading.ordinal == previous.ordinal
                            && !previous.finished && reading.tick >= previous.tick
                    })
                {
                    self.battle_trial = Some(reading);
                }
            }
            Event::LiveAttempt {
                ordinal, tape, label, tick, end_hash, commands, tactic_switches, reward, walking_decisions,
                walking_goal, walking_progress, battle_progress, opening_choice, tactical_decisions,
                stage, step, split, side, opponent, candidate, variant,
            } => {
                let name = format!("attempt-{ordinal:08}.live.rtsr");
                let path = tape.unwrap_or_else(|| Path::new("battle-attempts").join(&name));
                let walking = walking_live_stage(&stage);
                let tactical_verification = stage == "seeded_verify" && self.live_battle_verification();
                let probe = stage == "battle_probes" && self.continuous_battle_stage(&stage);
                let tactical = stage == "rl_battle" || tactical_verification;
                let active_pair = matches!(self.active_stage.as_str(), "seeded_verify" | "battle_probes")
                    && self.continuous_battle_stage(&self.active_stage);
                let superseded_stage = self.live_attempts.get(&ordinal).is_some_and(|previous| {
                    previous.stage != stage && self.active_stage == stage && previous.end_hash.is_some()
                });
                if path.file_name().and_then(|part| part.to_str()) == Some(name.as_str())
                    && path.components().all(|part| matches!(part, std::path::Component::Normal(_)))
                    && (!walking || self.active_stage.is_empty() || self.active_stage == stage)
                    && (!(tactical_verification || probe || active_pair) || self.active_stage == stage)
                    && (!tactical_verification || step > 0
                        && matches!(candidate.as_deref(), Some("rules" | "candidate"))
                        && matches!(side.as_deref(), Some("Allied" | "Enemy")))
                    && (!probe || step > 0 && side.as_deref() == Some("Allied")
                        && matches!(candidate.as_deref(), Some("rules" | "probe")))
                    && commands.as_ref().is_none_or(|bytes| {
                        walking && bytes.len() <= sim_core::range_replay::MAX_LIVE_COMMAND_BYTES
                    })
                    && tactic_switches.as_ref().is_none_or(|switches| {
                        (tactical || probe) && switches.len() <= sim_core::range_replay::MAX_TACTIC_SWITCHES
                            && switches.last().is_none_or(|last| last[0] < tick)
                    })
                    && (superseded_stage || self.live_attempts.get(&ordinal).is_none_or(|previous| {
                        previous.stage == stage && previous.path == path && previous.end_hash.is_none() && tick >= previous.tick
                            && (!(tactical_verification || probe) || previous.step == step && previous.label == label
                                && previous.side == side && previous.candidate == candidate)
                            && match (&previous.commands, &commands) {
                                (None, None) => true,
                                (Some(old), Some(new)) => new.starts_with(old),
                                _ => false,
                            }
                            && match (&previous.tactic_switches, &tactic_switches) {
                                (None, None) => true,
                                (Some(old), Some(new)) => new.starts_with(old)
                                    && new.get(old.len()).is_none_or(|switch| switch[0] >= previous.tick),
                                _ => false,
                            }
                    }))
                {
                    if superseded_stage {
                        self.live_attempts.remove(&ordinal);
                    }
                    let previous_attempt = self.live_attempts.get(&ordinal);
                    let previous = previous_attempt.map(|update| update.walking_decisions.as_slice())
                        .unwrap_or_default();
                    let walking_decisions = walking_decisions.filter(|decisions| {
                        walking && valid_walking_decisions(decisions) && decisions.starts_with(previous)
                    }).unwrap_or_else(|| previous.to_vec());
                    let walking_goal = self.live_attempts.get(&ordinal).and_then(|update| update.walking_goal)
                        .or_else(|| walking_goal.filter(|_| walking));
                    let walking_progress = walking_progress.filter(|progress| {
                        walking && progress.elapsed <= tick && progress.valid()
                    });
                    let battle_progress = battle_progress.filter(|progress| {
                        (matches!(stage.as_str(), "arena" | "league" | "rl_battle" | "seeded_verify") || probe)
                            && progress.valid()
                    });
                    let opening_choice = self.live_attempts.get(&ordinal).and_then(|update| update.opening_choice.clone())
                        .or_else(|| opening_choice.filter(|choice| stage == "rl_battle" && valid_opening_choice(choice)));
                    let previous_choices = previous_attempt.map(|update| update.tactical_decisions.as_slice())
                        .unwrap_or_default();
                    let tactical_decisions = tactical_decisions.filter(|choices| {
                        tactical && valid_tactical_decisions(choices)
                            && (!tactical_verification || candidate.as_deref() == Some("candidate"))
                            && choices.iter().all(|choice| choice.2.is_some() != tactical_verification)
                            && choices.starts_with(previous_choices)
                            && choices.last().is_none_or(|choice| choice.0 < tick)
                    }).unwrap_or_else(|| previous_choices.to_vec());
                    let opponent = previous_attempt.and_then(|update| update.opponent.clone())
                        .or_else(|| opponent.filter(|_| stage == "rl_battle"));
                    self.live_attempts.insert(ordinal, LiveAttempt {
                        path, label, tick, end_hash, commands, tactic_switches, reward, walking_decisions,
                        walking_goal, walking_progress, battle_progress, opening_choice, tactical_decisions,
                        stage, step, split, side, opponent, candidate, variant,
                    });
                    if self.live_attempts.len() > 64 {
                        self.live_attempts.pop_first();
                    }
                }
            }
            Event::Gate {
                stage,
                passed,
                message,
            } => self.gates.push((stage, passed, message)),
            Event::Status { status, message } => self.status = Some((status, message)),
            Event::Other => {}
        }
    }
}

fn manifest_entry(path: PathBuf) -> Option<Entry> {
    let meta = fs::symlink_metadata(path.join("run.json")).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return None;
    }
    let mut manifest: Manifest = serde_json::from_reader(File::open(path.join("run.json")).ok()?).ok()?;
    if manifest.schema != 1 {
        return None;
    }
    let learning_path = path.join("learning.json");
    if fs::symlink_metadata(&learning_path).is_ok_and(|m| m.file_type().is_file() && !m.file_type().is_symlink()) {
        if let Ok(file) = File::open(&learning_path) {
            if let Ok(extra) = serde_json::from_reader::<_, RunParameters>(file) {
                manifest.parameters.merge(extra);
            }
        }
    }
    Some(Entry { path, manifest })
}

pub(super) fn history_with_external(root: &Path, external: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = history(root)?;
    entries.extend(external_history(external)?);
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries.dedup_by(|a, b| a.path == b.path);
    entries.sort_by(|a, b| b.manifest.started_at.cmp(&a.manifest.started_at));
    entries.truncate(100);
    Ok(entries)
}

fn skip_external_subdir(name: &std::ffi::OsStr) -> bool {
    matches!(
        name.to_str(),
        Some(
            ".git"
                | "crates"
                | "data"
                | "docs"
                | "scripts"
                | "target"
                | ".venv-ml"
                | "__pycache__"
                | "node_modules"
        )
    )
}

fn external_history(root: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    match fs::symlink_metadata(root) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_dir() => return Ok(entries),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(entries),
        Err(e) => return Err(e),
    }
    let mut pending = vec![(root.to_path_buf(), 0_usize)];
    let mut visited = 0_usize;
    while let Some((directory, depth)) = pending.pop() {
        visited += 1;
        if visited > 2_048 || depth > 6 {
            break;
        }
        if directory.file_name().is_some_and(|name| name == "ml-run") {
            entries.extend(manifest_entry(directory));
            continue;
        }
        let children = match fs::read_dir(&directory) {
            Ok(children) => children,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) if depth > 0 => continue,
            Err(e) => return Err(e),
        };
        let mut children: Vec<_> = children
            .flatten()
            .filter(|entry| {
                entry
                    .file_type()
                    .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink())
                    && !skip_external_subdir(&entry.file_name())
            })
            .collect();
        children.sort_by_key(|entry| entry.file_name());
        pending.extend(children.into_iter().map(|entry| (entry.path(), depth + 1)));
    }
    Ok(entries)
}

pub(super) fn history(path: &Path) -> io::Result<Vec<Entry>> {
    let dirs = match fs::read_dir(path) {
        Ok(dirs) => dirs,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut dirs: Vec<_> = dirs
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|ty| ty.is_dir()))
        .collect();
    // Use the directory modification time so CLI runs with custom directory names are discoverable.
    dirs.sort_by_cached_key(|e| std::cmp::Reverse(e.metadata().and_then(|m| m.modified()).ok()));
    let mut entries: Vec<_> = dirs
        .into_iter()
        .filter_map(|dir| manifest_entry(dir.path()))
        .take(100)
        .collect();
    entries.sort_by(|a, b| b.manifest.started_at.cmp(&a.manifest.started_at));
    Ok(entries)
}

pub(super) struct Delta {
    pub path: PathBuf,
    pub manifest: Option<Manifest>,
    pub start: JournalCursor,
    pub cursor: JournalCursor,
    pub restarted: bool,
    pub caught_up: bool,
    pub activity: Activity,
    pub events: Vec<Event>,
    pub checkpoints: BTreeMap<PathBuf, PathBuf>,
    pub attempt_floor: Option<usize>,
    pub log: Option<Vec<String>>,
    pub error: Option<String>,
}

#[cfg(test)]
fn read(path: PathBuf, cursor: JournalCursor, with_log: bool) -> Delta {
    read_delta(path, cursor, with_log, cursor.offset == 0)
}

pub(super) fn read_delta(
    path: PathBuf,
    cursor: JournalCursor,
    with_log: bool,
    need_manifest: bool,
) -> Delta {
    let mut delta = Delta {
        path,
        manifest: None,
        start: cursor,
        cursor,
        restarted: false,
        caught_up: true,
        activity: Activity::Unknown,
        events: Vec::new(),
        checkpoints: BTreeMap::new(),
        attempt_floor: None,
        log: None,
        error: None,
    };
    let heartbeat = delta.path.join("runner.heartbeat");
    let age = |path: &Path| fs::metadata(path).ok()?.modified().ok()?.elapsed().ok();
    delta.activity = match age(&heartbeat) {
        Some(age) if age <= Duration::from_secs(15) => Activity::Recent,
        Some(_) => Activity::Stale,
        None if age(&delta.path.join("events.jsonl"))
            .is_some_and(|age| age <= Duration::from_secs(15)) =>
        {
            Activity::Recent
        }
        None => Activity::Unknown,
    };
    match read_events(&mut delta) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            delta.cursor = delta.start;
            delta.restarted = false;
            delta.events.clear();
            delta.error = Some(e.to_string());
        }
    }
    if need_manifest || delta.restarted {
        delta.manifest = manifest_entry(delta.path.clone()).map(|entry| entry.manifest);
    }
    let mut checkpoints = delta
        .events
        .iter()
        .filter_map(|event| match event {
            Event::Artifact { path, kind, .. } if kind == "checkpoint" => Some(path),
            _ => None,
        })
        .peekable();
    if checkpoints.peek().is_some() {
        delta.checkpoints = resolve_checkpoints(&delta.path, checkpoints);
    }
    if let Some(attempt_dir) = delta.events.iter().find_map(|event| match event {
        Event::Artifact { path, kind, .. } if super::is_attempt_kind(kind) => path.parent(),
        Event::Attempt { tape, kind, .. } if super::is_attempt_kind(kind) => tape.parent(),
        _ => None,
    }) {
        delta.attempt_floor = attempt_dir.components()
            .all(|part| matches!(part, std::path::Component::Normal(_))).then(|| {
            fs::read_dir(delta.path.join(attempt_dir))
                .ok()
                .map(|directory| {
                    directory
                        .flatten()
                        .filter_map(|entry| super::attempt_ordinal(&entry.path()))
                        .filter(|&ordinal| ordinal > 1)
                        .min()
                        .unwrap_or(usize::MAX)
                })
            }).flatten();
    }
    if with_log {
        delta.log = Some(log_tail(&delta.path.join("trainer.log")).unwrap_or_default());
    }
    delta
}

pub(super) fn resolve_checkpoints<'a>(
    run: &Path,
    paths: impl IntoIterator<Item = &'a PathBuf>,
) -> BTreeMap<PathBuf, PathBuf> {
    let Ok(root) = run.canonicalize() else {
        return BTreeMap::new();
    };
    paths
        .into_iter()
        .filter_map(|path| {
            let weights = root.join(path).canonicalize().ok()?;
            (weights.starts_with(&root) && weights.is_file()).then(|| (path.clone(), weights))
        })
        .collect()
}

fn read_events(delta: &mut Delta) -> io::Result<()> {
    let mut file = File::open(delta.path.join("events.jsonl"))?;
    let batch = read_journal(&mut file, delta.cursor)?;
    delta.restarted = batch.restarted;
    delta.cursor = batch.cursor;
    delta.caught_up = batch.caught_up;
    delta.events = batch.events;
    delta.error = batch.error;
    Ok(())
}

pub(super) struct JournalBatch<T> {
    pub cursor: JournalCursor,
    pub restarted: bool,
    pub caught_up: bool,
    pub events: Vec<T>,
    pub error: Option<String>,
}

pub(super) fn read_journal<T: serde::de::DeserializeOwned>(
    file: &mut File,
    mut cursor: JournalCursor,
) -> io::Result<JournalBatch<T>> {
    const BATCH_BYTES: u64 = 512 * 1024;
    const MAX_LINE_BYTES: usize = 128 * 1024;
    let original_size = file.metadata()?.len();
    let restarted = original_size < cursor.offset || tail_at(file, cursor.offset)? != cursor.tail;
    if restarted {
        cursor = JournalCursor::default();
    }
    file.seek(SeekFrom::Start(cursor.offset))?;
    let mut bytes = Vec::new();
    (&mut *file).take(BATCH_BYTES).read_to_end(&mut bytes)?;
    let mut consumed = 0;
    let mut events = Vec::new();
    let mut error = None;
    for _ in 0..2_048 {
        let remaining = &bytes[consumed..];
        let newline = remaining.iter().position(|byte| *byte == b'\n');
        if !cursor.skipping && newline.is_none() && remaining.len() <= MAX_LINE_BYTES {
            break;
        }
        let len = newline.map_or(remaining.len(), |end| end + 1);
        if len == 0 {
            break;
        }
        let position = cursor.offset + consumed as u64;
        if !cursor.skipping {
            if len > MAX_LINE_BYTES {
                error = Some(format!("Пропущена слишком длинная запись на позиции {position}"));
            } else {
                match serde_json::from_slice(&remaining[..len]) {
                    Ok(event) => events.push(event),
                    Err(_) => {
                        error = Some(format!("Пропущена повреждённая запись на позиции {position}"));
                    }
                }
            }
        }
        cursor.skipping = newline.is_none();
        consumed += len;
    }
    cursor.offset += consumed as u64;
    cursor.tail = tail_at(file, cursor.offset)?;
    let caught_up = original_size <= cursor.offset + (bytes.len() - consumed) as u64
        && !bytes[consumed..].contains(&b'\n');
    Ok(JournalBatch { cursor, restarted, caught_up, events, error })
}

fn tail_at(file: &mut File, offset: u64) -> io::Result<[u8; 32]> {
    let mut tail = [0; 32];
    let len = offset.min(tail.len() as u64) as usize;
    file.seek(SeekFrom::Start(offset - len as u64))?;
    file.read_exact(&mut tail[..len])?;
    Ok(tail)
}

fn log_tail(path: &Path) -> io::Result<Vec<String>> {
    let mut file = File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(8192);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(8192).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let text = if start == 0 {
        &text
    } else {
        text.split_once('\n').map_or("", |(_, tail)| tail)
    };
    let mut lines: Vec<_> = text
        .lines()
        .rev()
        .take(16)
        .map(|line| line.chars().take(150).collect())
        .collect();
    lines.reverse();
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn training_journal_resumes_partial_records_and_replays_ten_thousand_matches() {
        let dir = std::env::temp_dir().join(format!("rts-ml-journal-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("events.jsonl");
        let mut file = File::create(&path).unwrap();
        writeln!(
            file,
            r#"{{"type":"generation","stage":"league","step":1,"count":1200,"objective":"score"}}"#
        )
        .unwrap();
        for n in 0..1200 {
            writeln!(file, r#"{{"type":"candidate","stage":"league","step":1,"id":"C{n}","rank":{},"score":12.5,"parent":"seed"}}"#, n + 1).unwrap();
        }
        for n in 0..10_000 {
            writeln!(file, r#"{{"type":"match","stage":"league","step":1,"id":"C{}","arena":"ridge","side":"Allied","opponent":"Rules","score":12.5,"outcome":1}}"#, n % 1200).unwrap();
        }
        write!(
            file,
            r#"{{"type":"status","status":"complete","message":"done"}}"#
        )
        .unwrap();
        let mut run = Run {
            path: dir.clone(),
            ..Default::default()
        };
        loop {
            let delta = read(dir.clone(), run.cursor, false);
            assert!(delta.error.is_none());
            if delta.start == delta.cursor {
                break;
            }
            run.cursor = delta.cursor;
            for value in delta.events {
                run.add(value);
            }
        }
        let generation = &run.generations[&(String::from("league"), 1)];
        assert_eq!(generation.candidates.len(), 1200);
        assert_eq!(generation.candidates[0].parent.as_deref(), Some("seed"));
        assert_eq!(generation.matches.len(), 10_000);
        assert!(run.status.is_none());
        writeln!(file).unwrap();
        let delta = read(dir.clone(), run.cursor, false);
        assert_eq!(delta.events.len(), 1);
        run.add(delta.events.into_iter().next().unwrap());
        assert_eq!(run.status.unwrap().0, "complete");
        drop(file);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn training_journal_recovers_after_oversized_record_and_replacement() {
        let dir = std::env::temp_dir().join(format!("rts-ml-recovery-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("events.jsonl");
        let mut bytes = vec![b'x'; 1200 * 1024];
        bytes.extend_from_slice(b"\n{\"type\":\"broken\"\n{\"type\":\"status\",\"status\":\"complete\",\"message\":\"old\"}\n");
        fs::write(&path, bytes).unwrap();
        let mut run = Run {
            path: dir.clone(),
            ..Default::default()
        };
        for _ in 0..4 {
            let delta = read(dir.clone(), run.cursor, false);
            super::super::apply(&mut run, delta, false);
            if run.caught_up {
                break;
            }
        }
        assert!(run.caught_up);
        assert_eq!(run.status.as_ref().unwrap().1, "old");
        assert!(
            run.error
                .as_ref()
                .is_some_and(|message| message.contains("повреждённая"))
        );

        // Force the reader to handle both shortening and replacement without an offset decrease.
        for message in ["short", "wider"] {
            let replacement = format!(
                "{{\"type\":\"status\",\"status\":\"failed\",\"message\":\"{message}\"}}\n"
            );
            fs::write(&path, replacement).unwrap();
            let delta = read(dir.clone(), run.cursor, false);
            assert!(delta.restarted);
            super::super::apply(&mut run, delta, false);
            assert_eq!(run.status.as_ref().unwrap().1, message);
            assert!(run.error.is_none());
        }
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn training_heartbeat_expires_even_when_the_journal_stays_unchanged() {
        let dir = std::env::temp_dir().join(format!("rts-ml-heartbeat-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("runner.heartbeat");
        let file = File::create(&path).unwrap();
        assert!(read(dir.clone(), JournalCursor::default(), false).activity == Activity::Recent);
        file.set_modified(std::time::SystemTime::now() - Duration::from_secs(60))
            .unwrap();
        assert!(read(dir.clone(), JournalCursor::default(), false).activity == Activity::Stale);
        drop(file);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn external_history_discovers_node_local_runs_without_leaving_its_root() {
        let dir = std::env::temp_dir().join(format!("rts-ml-external-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for node in 0..16_u64 {
            let base = dir.join(format!("runs/research/nodes/node_{node}"));
            for obj in 0..150_u32 {
                fs::create_dir_all(base.join(format!(".git/objects/{obj:03}"))).unwrap();
            }
            fs::create_dir_all(base.join("crates/sim-core/src")).unwrap();
            let run = base.join("ml-run");
            fs::create_dir_all(&run).unwrap();
            fs::write(
                run.join("run.json"),
                format!(
                    r#"{{"schema":1,"trainer":"battle","profile":"quick","started_at":"2026-12-01T00:{node:02}:00+00:00","seed":{node},"threads":1,"python":"3"}}"#
                ),
            )
            .unwrap();
            fs::write(
                run.join("events.jsonl"),
                "{\"type\":\"status\",\"status\":\"complete\",\"message\":\"done\"}\n",
            )
            .unwrap();
        }
        fs::create_dir_all(dir.join("native")).unwrap();
        fs::write(dir.join("runs/research/run.json"), "not an RTS manifest").unwrap();
        let entries = history_with_external(&dir.join("native"), &dir.join("runs")).unwrap();
        assert_eq!(entries.len(), 16);
        assert_eq!(entries[0].manifest.seed, 15);
        assert_eq!(entries[15].manifest.seed, 0);
        fs::remove_dir_all(dir).unwrap();
    }
}
