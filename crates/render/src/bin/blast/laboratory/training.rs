#[path = "training/battle_review.rs"]
pub(super) mod battle_review;
#[path = "training/campaign.rs"]
mod campaign;
#[path = "training/comparison.rs"]
mod comparison;
#[path = "training/data.rs"]
mod data;
#[path = "training/spatial.rs"]
mod spatial;
#[path = "training/view.rs"]
mod view;

pub(super) use view::clean_watch_label;
pub use spatial::{draw as spatial_draw, register as register_spatial};

use super::{replay::{Replay, TrainingStart}, ui, Laboratory};
use crate::{frontend, panel, Scene};
use bevy::input::{keyboard::KeyboardInput, ButtonState};
use bevy::prelude::*;
use data::{Delta, Entry, Run, Trainer};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const OPENING_CHECK_PROFILE: &str = "opening-check";
const CONTACT_CHECK_PROFILE: &str = "contact-check";
const TACTIC_PROBE_PROFILE: &str = "tactic-probes";
const REFLECTION_CHECK_PROFILE: &str = "mirror-check";

pub(super) const CAPTURE_LOOPLAB_LIVE: &str = "ml-training-looplab-live";
pub(super) const CAPTURE_LOOPLAB_STOP: &str = "ml-training-looplab-stop";
pub(super) const CAPTURE_LOOPLAB_FOLLOW: &str = "ml-training-looplab-follow";

#[derive(Component, Clone, Copy)]
pub(crate) enum Action {
    Close,
    SpatialOpen(Option<usize>),
    MotionVersion(usize, i8),
    SpatialFollow(bool),
    BattleOpen(Option<usize>),
    BattleWatch(bool),
    BattleLive,
    Recordings,
    BattleSample(usize),
    Spatial(spatial::Control),
    Trainer(usize),
    Reinforcement(bool),
    Full(bool),
    Motor(bool),
    Settings(bool),
    LaunchParameters(bool),
    History(bool),
    Details(bool),
    UseLoopLab(bool),
    RunFilter(RunFilter),
    EditNumber(NumberField),
    Option(usize, i8),
    ResetBudget,
    Start,
    LoopLab,
    LoopLabOpen,
    Campaigns(bool),
    CampaignPage(i8),
    CampaignSelect(usize),
    CampaignFolder,
    CampaignOpen,
    CampaignReplayPage(i8),
    CampaignReplay(usize),
    ConfirmStop(bool),
    Stop,
    Browse(usize),
    HistoryPage(i8),
    Pin,
    ComparePicker(bool),
    CompareChoose(usize),
    CompareSwap,
    CompareSplit(Option<usize>),
    CompareMetric(comparison::Metric),
    CompareIncomplete(bool),
    CompareCase(usize),
    CompareVerifiedMatch(u32, usize),
    CompareAllCases,
    CompareMatch(usize, usize),
    CloseCompareMatch,
    Tab(Tab),
    Course(usize),
    CourseRecordings(Option<usize>),
    CoursePoint(Option<u32>),
    Stage(usize),
    Metric(usize),
    FollowPlot,
    StepPlot(i8),
    PlotPoint(usize, u32),
    PlayPlotRecording(usize, u32, usize),
    InspectGeneration(Tab, usize, u32),
    ShowChart,
    Generation(usize),
    Latest,
    Page(usize),
    Candidate(usize),
    CandidateRecordings(usize),
    CandidateRecordingPage(usize),
    BackToCandidates,
    AllMatches,
    Opponent(Option<usize>),
    MatchDetail(usize),
    Open(usize),
    Folder,
    Log,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NumberField {
    Budget(usize),
    Parameter(usize),
}

const BUDGET_FIELDS: [&str; 4] = ["epochs", "generations", "population", "threads"];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum RunFilter {
    #[default]
    All,
    Local,
    LoopLab,
}

struct NumberEdit {
    field: NumberField,
    text: String,
    replace: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    Curves,
    Courses,
    Unseen,
    Population,
    Matches,
    Attempts,
    Comparison,
    Reports,
    Campaign,
}

#[derive(Component)]
pub(crate) struct Sheet {
    main: Entity,
    detail: Entity,
    spatial: Entity,
}

#[derive(Default)]
pub(crate) struct RenderedSheet {
    visible: bool,
    card: Option<RunCardState>,
    detail: Option<view::DetailsPane>,
}

#[derive(PartialEq, Eq)]
struct RunCardState {
    path: PathBuf,
    has_manifest: bool,
    watched_campaign: bool,
    activity: data::Activity,
    caught_up: bool,
    terminal: Option<String>,
    attempt: Option<campaign::NodeAttempt>,
    active_attempt: Option<campaign::NodeAttempt>,
    stopped: bool,
    notice: String,
}

pub(super) struct BattleRequest {
    pub run: PathBuf,
    pub weights: PathBuf,
    pub label: String,
    pub follow: bool,
}

pub(super) struct BattleFollow {
    pub run: PathBuf,
    pub loaded: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BattleSample {
    run: PathBuf,
    attempt: Option<campaign::NodeAttempt>,
    index: usize,
    pub(super) path: PathBuf,
    sha256: Option<String>,
    live: Option<usize>,
    pub walking: bool,
    pub reinforcement: bool,
    pub walking_goal: Option<[i32; 2]>,
    pub candidate_side: Option<usize>,
    pub team_role: Option<&'static str>,
    pub rules_control: bool,
    pub probe: Option<TacticProbe>,
    opening_choice: Option<data::OpeningChoice>,
    tactical_decisions: Vec<data::TacticalDecision>,
    tactic_titles: Vec<data::TacticTitle>,
    pub label: String,
    pub context: String,
    pub league: bool,
    pub verification: bool,
    pub follow: bool,
    campaign: Option<campaign::ReplayArtifact>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TacticProbe {
    arena: String,
    side: usize,
    pub tick: u32,
}

impl BattleSample {
    pub fn same_run(&self, other: &Self) -> bool {
        self.run == other.run
    }

    pub fn archived(&self) -> bool {
        self.campaign.is_some()
    }

    pub fn live(&self) -> bool {
        self.live.is_some()
    }
}

fn battle_side(side: &str) -> Option<usize> {
    match side {
        "Allied" => Some(0),
        "Enemy" => Some(1),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct BattleTeam {
    pub units: usize,
    pub alive: usize,
    pub armed: usize,
    hull_loss: f64,
}

impl BattleTeam {
    pub(super) fn damage(&self) -> f64 {
        self.hull_loss / self.units.max(1) as f64
    }
}

pub(super) fn watch_battle_teams(lab: &Laboratory, sim: &sim_core::blast::BlastRange) -> Option<[BattleTeam; 2]> {
    if !battle_review::installed(lab, sim) {
        return None;
    }
    let mut teams = [BattleTeam::default(), BattleTeam::default()];
    for (id, unit) in sim.units.iter().enumerate() {
        let team = &mut teams[usize::from(!sim.allied(id))];
        team.units += 1;
        if unit.status.alive {
            team.alive += 1;
            team.armed += usize::from(unit.status.weapon);
        }
        let (lost, total) = sim_core::battle_ai_ml::unit_hull_loss(unit);
        team.hull_loss += lost as f64 / total as f64;
    }
    teams.iter().all(|team| team.units > 0).then_some(teams)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchCadence {
    All,
    Every(u32),
    Leaders,
    League,
    Checks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchAction {
    Previous,
    Next,
    Latest,
    Follow,
    Cadence(WatchCadence),
    Tick(usize),
    Metrics,
    Supports,
    SupportCamera,
    SupportLeg(bool),
    SupportAllLegs,
    SupportEvent,
    SupportFrame(bool),
    Decisions,
    Decision(bool),
    TacticChoice(usize),
    Pair,
}

pub(super) const ATTEMPT_TICKS: usize = 160;
const MAX_WATCH_FAILURES: usize = 3;
const WATCH_FAILURE_LIMIT: &str = "Следование приостановлено после трёх ошибок подряд.";

#[derive(PartialEq, Eq)]
struct WatchTargetKey {
    artifact_count: usize,
    attempt_floor: Option<usize>,
    cadence: Option<WatchCadence>,
    after: Option<usize>,
    bad_count: usize,
}

#[derive(Default)]
pub(super) struct WatchControls {
    pub command: Option<WatchAction>,
    pub current: usize,
    pub total: usize,
    pub phase: String,
    pub loading: bool,
    pub waiting: bool,
    pub archived: bool,
    pub has_supports: bool,
    pub show_supports: bool,
    pub has_battle: bool,
    pub show_decisions: bool,
    has_pair: bool,
    pub review_actor: Option<usize>,
    pub review_trace: Option<u64>,
    pub step_review: super::locomotion::StepReview,
    pub support_leg: Option<usize>,
    pub support_leg_count: usize,
    pub support_camera: Option<(Transform, f32)>,
    pub support_camera_locked: bool,
    pub show_metrics: bool,
    pub live_run: bool,
    pub live_reward: Option<f64>,
    walking_decisions: Vec<data::WalkingDecision>,
    pub metric: String,
    metric_cursor: Option<data::JournalCursor>,
    pub scrubbing: bool,
    pub(super) failed_playback: bool,
    pub error: String,
    pub cadence: Option<WatchCadence>,
    has_training: bool,
    pub has_league: bool,
    pub has_checks: bool,
    pub skipped: usize,
    pub ticks: Vec<(usize, Color)>,
    tick_key: Option<(data::JournalCursor, PathBuf, usize, bool, usize, Option<WatchCadence>)>,
    has_previous: bool,
    has_next: bool,
    target_run: (PathBuf, Option<campaign::NodeAttempt>),
    target: Option<(WatchTargetKey, Option<(usize, usize)>)>,
    skipped_bad: std::collections::BTreeSet<usize>,
    skipped_live: std::collections::BTreeSet<PathBuf>,
    skipped_checks: Vec<campaign::ReplayArtifact>,
    failures: usize,
}

impl WatchControls {
    pub(super) fn set_support_leg_count(&mut self, count: usize) {
        self.support_leg_count = count;
        self.support_leg = self.support_leg.filter(|&leg| leg < count);
    }

    pub(super) fn focus_support_leg(&mut self, leg: usize) {
        if leg < self.support_leg_count {
            self.support_leg = Some(leg);
            self.support_camera_locked = true;
        }
    }

    pub(super) fn walking_reason(&self, elapsed: u32) -> Option<&'static str> {
        use data::WalkingReason;
        let next = self.walking_decisions.partition_point(|(tick, _)| *tick < elapsed);
        let (_, reason) = self.walking_decisions.get(next.checked_sub(1)?)?;
        Some(match reason {
            WalkingReason::Starting => "Первые шаги по маршруту",
            WalkingReason::Progress => "Продвигается к цели",
            WalkingReason::Exploration => "Учебная проба действия",
            WalkingReason::Learned => "Модель выбрала манёвр по своему опыту",
            WalkingReason::Route => "Модель оставила обычный маршрут",
            WalkingReason::Paired => "Сравнили шаги, оставили обычный маршрут",
            WalkingReason::Rules => "Ведут обычные правила",
            WalkingReason::Unknown => return None,
        })
    }

    pub(super) fn verified_playback(&mut self) {
        self.failures = 0;
        self.failed_playback = false;
    }

    pub fn allows(&self, action: WatchAction) -> bool {
        let can_navigate = !self.loading && !self.scrubbing;
        match action {
            WatchAction::Previous => can_navigate && self.has_previous,
            WatchAction::Next => can_navigate && self.has_next,
            WatchAction::Latest => {
                can_navigate && if self.archived { self.has_previous } else { self.total > 0 }
            }
            WatchAction::Follow => !self.archived || self.failures >= MAX_WATCH_FAILURES,
            WatchAction::Tick(slot) => can_navigate && slot < self.ticks.len(),
            WatchAction::Metrics => true,
            WatchAction::Supports => self.has_supports,
            WatchAction::SupportCamera => self.has_supports && self.show_supports,
            WatchAction::SupportLeg(_) | WatchAction::SupportAllLegs =>
                self.show_supports && self.support_leg_count > 0,
            WatchAction::SupportFrame(_) | WatchAction::SupportEvent =>
                can_navigate && self.has_supports && self.show_supports,
            WatchAction::Decisions => self.has_battle,
            WatchAction::Decision(_) | WatchAction::TacticChoice(_) => can_navigate,
            WatchAction::Pair => can_navigate && self.has_pair,
            WatchAction::Cadence(WatchCadence::League) => self.has_league,
            WatchAction::Cadence(WatchCadence::Checks) => self.has_checks,
            WatchAction::Cadence(_) => !self.archived || self.has_training,
        }
    }
}

pub(super) fn walking_command(record: &sim_core::blast::battle::commands::Record) -> bool {
    use sim_core::blast::battle::{commands::Command, Order};
    record.outcome.accepted() && matches!(record.command,
        Command::Order { actor: 0, order: Order::Move, destination: Some(_) }
        | Command::Order { actor: 0, order: Order::Pilot { fire: false, .. }, destination: None }
    )
}

pub(super) fn support_frame_target(lab: &Laboratory, forward: bool) -> Option<u32> {
    if lab.training_sample.is_none() || lab.replay.live_unsealed() || lab.replay.target.is_some()
        || lab.training_watch.failed_playback || !lab.training_watch.allows(WatchAction::SupportFrame(forward))
    {
        return None;
    }
    let (start, end) = lab.replay.bounds()?;
    let current = lab.replay.position?;
    let tick = if forward { current.checked_add(1)? } else { current.checked_sub(1)? };
    (start..=end).contains(&tick).then_some(tick)
}

pub(super) fn support_event_target(lab: &Laboratory) -> Option<u32> {
    let watch = &lab.training_watch;
    if lab.training_sample.is_none() || lab.replay.live_unsealed() || lab.replay.target.is_some()
        || watch.failed_playback || !watch.allows(WatchAction::SupportEvent)
    {
        return None;
    }
    let (start, _) = lab.replay.bounds()?;
    let current = lab.replay.position?;
    let (tick, _) = watch.step_review.event_at_for(current, watch.support_leg)?;
    (start..current).contains(&tick).then_some(tick)
}

pub(super) fn decision_controls(lab: &Laboratory) -> bool {
    let Some(sample) = &lab.training_sample else { return false };
    let Some(tape) = &lab.replay.tape else { return false };
    if lab.replay.live_unsealed() || lab.replay.recording {
        return false;
    }
    if sample.walking {
        sample.reinforcement && lab.training_watch.show_supports && !tape.records.is_empty()
    } else {
        lab.training_watch.show_decisions
            && tape.tactics.as_ref().is_some_and(|tactics| {
                !sample.tactical_decisions.is_empty() || !tactics.switches().is_empty()
            })
    }
}

pub(super) fn decision_target(lab: &Laboratory, forward: bool) -> Option<u32> {
    if !decision_controls(lab) || !lab.training_watch.allows(WatchAction::Decision(forward))
        || lab.training_watch.failed_playback || lab.training_replay_pending.is_some() || lab.replay.target.is_some()
    {
        return None;
    }
    let at = lab.replay.position?;
    let tape = lab.replay.tape.as_ref()?;
    // Both records name the tick before the command is reflected in the world.
    let before = |tick: u32| {
        let frame = tick.saturating_add(1);
        frame < at || forward && frame == at
    };
    let sample = lab.training_sample.as_ref()?;
    let tick = if sample.walking {
        let records = &tape.records;
        let i = records.partition_point(|record| before(record.assigned_tick));
        if forward {
            records[i..].iter().find(|record| walking_command(record))
        } else {
            records[..i].iter().rfind(|record| walking_command(record))
        }?.assigned_tick
    } else if !sample.tactical_decisions.is_empty() {
        let choices = &sample.tactical_decisions;
        let i = choices.partition_point(|choice| before(choice.0));
        if !forward && i == 0 {
            return (tape.start < at).then_some(tape.start);
        }
        choices.get(if forward { i } else { i - 1 })?.0
    } else {
        let switches = tape.tactics.as_ref()?.switches();
        let i = switches.partition_point(|switch| before(switch[0]));
        if !forward && i == 0 {
            return (tape.start < at).then_some(tape.start);
        }
        switches.get(if forward { i } else { i - 1 })?[0]
    };
    (tape.start <= tick && tick < tape.end).then(|| tick + 1)
}

pub(super) fn tactic_choice_target(lab: &Laboratory, slot: usize) -> Option<u32> {
    if lab.replay.live_unsealed() || lab.replay.target.is_some()
        || !lab.training_watch.allows(WatchAction::TacticChoice(slot))
    {
        return None;
    }
    battle_review::tactic_choices(lab)?.slot(slot).map(|(_, tick)| tick)
}

#[derive(Clone)]
enum ReplaySource {
    Campaign(campaign::ReplayArtifact, bool),
    Battle(BattleSample),
}

struct Scan {
    history: Option<std::io::Result<Vec<Entry>>>,
    campaigns: Option<std::io::Result<Vec<campaign::Campaign>>>,
    campaign_details: Option<CampaignScan>,
    watch_node: Option<(String, campaign::NodeAttempt, PathBuf)>,
    selected: Option<Delta>,
    pinned: Option<Delta>,
}

struct CampaignScan {
    id: String,
    requested_page: usize,
    details: campaign::Details,
    history: campaign::History,
}

struct SubmittedRun {
    id: String,
    generation: Option<String>,
}

#[derive(PartialEq, Eq)]
enum StopTarget {
    Local(PathBuf),
    LoopLab { id: String, generation: String, attempt: campaign::NodeAttempt },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReplayLoadOrigin {
    Training,
    Watch,
    Autoplay,
    Prefetch,
    CampaignCheck,
}

struct ReplayLoad {
    recording: Option<ReplaySource>,
    receiver: Mutex<Receiver<Result<Replay, String>>>,
    origin: ReplayLoadOrigin,
}

#[derive(Default, serde::Deserialize)]
struct LoopLabConnection {
    url: Option<String>,
    run_root: Option<PathBuf>,
    training_python: Option<PathBuf>,
}

#[derive(Clone, Copy)]
enum LoopLabCommand {
    Start,
    Stop,
}

struct LoopLabReply {
    status: ExitStatus,
    report: Result<serde_json::Value, String>,
}

type PendingLoopLab = Mutex<Receiver<Result<LoopLabReply, String>>>;

struct LocalTrainer {
    path: PathBuf,
    trainer: String,
    stop: mpsc::Sender<()>,
    updates: Mutex<Receiver<LocalTrainerUpdate>>,
}

enum LocalTrainerUpdate {
    Finished(Result<ExitStatus, String>),
    StopFailed(std::io::Error),
    WaitFailed(std::io::Error),
}

#[derive(Resource)]
pub struct Training {
    font: TextFont,
    repo: Option<PathBuf>,
    root: Option<PathBuf>,
    external_root: Option<PathBuf>,
    looplab_connection: LoopLabConnection,
    trainers: Vec<Trainer>,
    trainer: usize,
    full: bool,
    motor: bool,
    settings: bool,
    launch_parameters: bool,
    history_open: bool,
    details_open: bool,
    budget: [Option<u32>; 4],
    number_edit: Option<NumberEdit>,
    number_error: Option<(NumberField, String)>,
    use_looplab: bool,
    walking_reinforcement: bool,
    battle_reinforcement: bool,
    run_filter: RunFilter,
    options: BTreeMap<String, data::Value>,
    history: Vec<Entry>,
    run_list_revision: u64,
    campaign_detail_revision: u64,
    history_page: usize,
    selected: Run,
    pinned: Option<Run>,
    comparison: comparison::Selection,
    spatial: spatial::Stage,
    spatial_follow: bool,
    spatial_versions: [Option<usize>; 2],
    pending_battle: Option<BattleRequest>,
    pending_replay: Option<ReplaySource>,
    replay_load: Option<ReplayLoad>,
    open_result: Mutex<Option<Receiver<Result<(), String>>>>,
    child: Option<LocalTrainer>,
    looplab: Option<PendingLoopLab>,
    looplab_url: Option<String>,
    launched_campaign: Option<SubmittedRun>,
    stop_request: Option<PendingLoopLab>,
    stop_receipt: Option<(String, campaign::NodeAttempt)>,
    auto_watch: bool,
    awaiting_broadcast: bool,
    bad_first_attempts: std::collections::BTreeSet<PathBuf>,
    bad_first_checks: Vec<campaign::ReplayArtifact>,
    watch_campaign: Option<String>,
    watch_node: Option<campaign::NodeAttempt>,
    campaigns_open: bool,
    campaigns: Vec<campaign::Campaign>,
    campaigns_error: Option<String>,
    campaign_page: usize,
    campaign_replay_page: usize,
    campaign_id: Option<String>,
    campaign_details: Option<campaign::Details>,
    campaign_history: Option<campaign::History>,
    last_campaign_scan: Option<Instant>,
    child_exits: BTreeMap<PathBuf, ExitStatus>,
    confirm_stop: Option<StopTarget>,
    stopping: bool,
    tab: Tab,
    course: Option<usize>,
    course_recordings_only: bool,
    course_point: Option<u32>,
    stage: Option<usize>,
    metric: Option<String>,
    chart_step: Option<u32>,
    generation: Option<(String, u32)>,
    candidate: Option<String>,
    candidate_recording_page: usize,
    candidate_page: usize,
    opponent: Option<String>,
    match_detail: Option<usize>,
    page: usize,
    notice: String,
    scan: Mutex<Option<Receiver<Scan>>>,
    last_poll: Option<Instant>,
    last_history: Option<Instant>,
    fixture: bool,
    fixture_focus: bool,
    fixture_stop_requested: bool,
}

pub(super) fn is_attempt_kind(kind: &str) -> bool {
    matches!(kind, "battle-attempt" | "walking-attempt" | "walking-check")
}

fn sample_looplab_node(path: &Path) -> Option<u64> {
    let nodes_child = path.parent()?;
    let parent = nodes_child.parent()?;
    (parent.file_name()?.to_str()? == "nodes").then_some(())?;
    nodes_child
        .file_name()?
        .to_str()?
        .strip_prefix("node_")?
        .parse()
        .ok()
}

fn attempt_ordinal(path: &Path) -> Option<usize> {
    path.file_name()?
        .to_str()?
        .strip_prefix("attempt-")?
        .strip_suffix(".rtsr")?
        .parse()
        .ok()
}

fn repo() -> Option<PathBuf> {
    [
        std::env::var_os("RTS_ML_REPO").map(PathBuf::from),
        std::env::current_dir().ok(),
        std::env::current_exe().ok(),
    ]
    .into_iter()
    .flatten()
    .find_map(|path| {
        path.ancestors()
            .find(|parent| parent.join("scripts/ml-lab.py").is_file())
            .map(Path::to_owned)
    })
}

impl Training {
    fn unseen_reference(&self) -> (&'static str, &'static str) {
        match self.manifest_for(&self.selected).map(|manifest| manifest.profile.as_str()) {
            Some("self-play" | OPENING_CHECK_PROFILE) => ("rules", "Обычные правила"),
            Some(CONTACT_CHECK_PROFILE) => ("stock", "Без смены приказа"),
            _ => ("stock", "Текущая модель"),
        }
    }

    fn contact_check(&self) -> bool {
        self.manifest_for(&self.selected).is_some_and(|manifest| manifest.profile == CONTACT_CHECK_PROFILE)
    }

    fn contact_gain_training(&self) -> bool {
        self.manifest_for(&self.selected).is_some_and(|manifest|
            manifest.parameters.algorithm.as_deref() == Some("supervised-contact-gain"))
    }

    fn forecast_breadth_training(&self) -> bool {
        self.manifest_for(&self.selected).is_some_and(|manifest|
            manifest.parameters.algorithm.as_deref() == Some("learned-contact-breadth"))
    }

    fn contact_broadcast(&self) -> bool {
        self.contact_check() || self.forecast_breadth_training()
            && self.manifest_for(&self.selected).is_some_and(|manifest| !manifest.parameters.watch_seeds.is_empty())
    }

    fn active_contact_check(&self) -> bool {
        self.contact_broadcast()
            && self.selected.status.is_none()
            && self.selected.activity == data::Activity::Recent
            && !self.watched_attempt_stopped()
    }

    fn contact_can_follow(&self) -> bool {
        self.active_contact_check()
            && matches!(view::stage_preview(self, &self.selected.active_stage), Some(data::StagePreview::Live))
    }

    fn contact_can_queue(&self) -> bool {
        self.contact_can_follow() || (self.active_contact_check()
            && (self.contact_gain_training() || self.forecast_breadth_training())
            && matches!(self.selected.active_stage.as_str(), "" | "oracle" | "target_pairs")
            && self.manifest_for(&self.selected).is_some_and(|manifest| !manifest.parameters.watch_seeds.is_empty()))
    }

    fn stage_broadcasts(&self) -> bool {
        !self.selected.path.as_os_str().is_empty()
            && self.selected.status.is_none()
            && !self.watched_attempt_stopped()
            && matches!(view::stage_preview(self, &self.selected.active_stage), Some(data::StagePreview::Live))
    }

    fn can_await_broadcast(&self) -> bool {
        self.stage_broadcasts() && self.selected.activity == data::Activity::Recent
    }

    fn waiting_for_live(&self) -> bool {
        self.awaiting_broadcast || self.contact_broadcast() && self.auto_watch
    }

    fn unseen_replay(&self, role: &str, arena: &str, side: &str) -> Option<usize> {
        self.battle_samples(false).find(|&index| {
            let artifact = &self.selected.artifacts[index];
            artifact.2 == "seeded_verify" && self.selected.attempts.get(&artifact.0).is_some_and(|attempt| {
                attempt.candidate.as_deref() == Some(role)
                    && attempt.arena.as_deref() == Some(arena)
                    && attempt.side.as_deref() == Some(side)
            })
        })
    }

    fn battle_samples(&self, league: bool) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.selected
            .artifacts
            .iter()
            .enumerate()
            .filter_map(move |(index, artifact)| {
                let kind = artifact.4.as_str();
                (if league {
                    kind == "battle-league"
                } else {
                    (is_attempt_kind(kind) || kind == "battle-preview")
                        && self.selected.retains_attempt(&artifact.0)
                })
                .then_some(index)
            })
    }

    fn course_replay(&self, course: usize, weights: &str) -> Option<usize> {
        self.battle_samples(false).rev().find(|&index| {
            let artifact = &self.selected.artifacts[index];
            artifact.4 == "walking-attempt" && self.selected.attempts.get(&artifact.0).is_some_and(|attempt| {
                attempt.course == Some(course) && attempt.weights.as_deref() == Some(weights)
            })
        })
    }

    fn course_check(&self, course: usize, role: &str) -> Option<(usize, &data::AttemptMetadata)> {
        self.battle_samples(false).rev().find_map(|index| {
            let artifact = &self.selected.artifacts[index];
            let attempt = self.selected.attempts.get(&artifact.0)?;
            (artifact.4 == "walking-check" && attempt.course == Some(course)
                && attempt.candidate.as_deref() == Some(role)).then_some((index, attempt))
        })
    }

    fn battle_sample(&self, index: usize, follow: bool) -> Option<BattleSample> {
        let artifact = self.selected.artifacts.get(index)?;
        let kind = artifact.4.as_str();
        let metadata = self.selected.attempts.get(&artifact.0);
        let score = metadata.filter(|m| m.split.as_deref() != Some("MOBILITY_CHECK")).and_then(|m| m.score);
        let walking_attempt = matches!(kind, "walking-attempt" | "walking-check");
        let opening_check = artifact.2 == "seeded_verify" && self.unseen_reference().0 == "rules";
        let forecast_metadata = metadata.filter(|_| artifact.2 == "seeded_verify" && self.forecast_breadth_training());
        let forecast_mode = forecast_metadata.and_then(|m| {
            let role = m.candidate.as_deref()?;
            view::FORECAST_MODES.iter().find_map(|&(id, name)| (id == role).then_some(name))
        });
        let label = forecast_metadata.and_then(|m| {
            let arena = view::unseen_case_name(m.arena.as_deref()?, m.side.as_deref()?);
            Some(format!("{arena} · {}", forecast_mode?))
        });
        let contact_role = metadata.filter(|_| artifact.2 == "seeded_verify" && self.contact_check())
            .and_then(|m| match m.candidate.as_deref() {
                Some("stock") => Some("штатный приказ"),
                Some("candidate") => Some("проверяемый приказ"),
                _ => None,
            });
        let probe = self.probe_metadata(index).and_then(|metadata| Some(TacticProbe {
            arena: metadata.arena.clone()?,
            side: battle_side(metadata.side.as_deref()?)?,
            tick: metadata.tactic_probe_tick?,
        }));
        (is_attempt_kind(kind) || matches!(kind, "battle-preview" | "battle-league"))
        .then(|| BattleSample {
            run: self.selected.path.clone(),
            attempt: self.watch_node,
            index,
            path: artifact.0.clone(),
            sha256: metadata.map(|m| m.sha256.clone()),
            live: None,
            walking: walking_attempt || self.trainer_for(&self.selected) == Some("walking"),
            reinforcement: opening_check || (artifact.2 == "seeded_verify" && self.contact_check())
                || matches!(artifact.2.as_str(), "rl_walk" | "rl_verify" | "rl_battle" | "battle_probes"),
            walking_goal: metadata.and_then(|m| m.walking_goal),
            candidate_side: metadata.and_then(|m| m.side.as_deref()).and_then(battle_side),
            team_role: forecast_mode.or(contact_role).or_else(|| {
                (artifact.2 == "battle_probes").then_some("пробная тактика")
            }),
            rules_control: (opening_check || probe.is_some() || kind == "walking-check")
                && metadata.is_some_and(|m| m.candidate.as_deref() == Some("rules")),
            probe,
            opening_choice: metadata.and_then(|m| m.opening_choice.clone()),
            tactical_decisions: metadata.and_then(|m| m.tactical_decisions.clone()).unwrap_or_default(),
            tactic_titles: self.selected.manifest.as_ref().map(|m| m.parameters.tactics.clone()).unwrap_or_default(),
            label: view::attempt_label(label.as_deref().unwrap_or(&artifact.1), score, walking_attempt),
            context: {
                let raw = view::attempt_context(
                    &artifact.2,
                    artifact.3,
                    metadata.and_then(|m| m.split.as_deref()),
                    score,
                    walking_attempt,
                    metadata.and_then(|m| m.variant),
                );
                let stage_title = view::training_stage_name(self, &artifact.2);
                let default_title = view::stage_name(&artifact.2);
                if artifact.2 == "rl_walk" && stage_title != default_title {
                    raw.replacen(default_title, stage_title, 1)
                } else {
                    raw
                }
            },
            league: artifact.4 == "battle-league",
            verification: artifact.2 == "seeded_verify" || kind == "walking-check",
            follow,
            campaign: None,
        })
    }

    fn live_sample(&self, ordinal: usize, follow: bool) -> Option<BattleSample> {
        let progress = self.selected.live_attempts.get(&ordinal)?;
        let stage = &progress.stage;
        let name = view::training_stage_name(self, stage);
        let battle_check = stage == "seeded_verify" && self.selected.live_battle_verification();
        let battle_probe = stage == "battle_probes";
        let context = if stage == "rl_walk" && name != view::stage_name(stage) {
            format!("{name} · попытка {}", progress.step)
        } else if battle_check {
            format!("{name} · пара {}", progress.step)
        } else {
            view::attempt_context(stage, progress.step, progress.split.as_deref(), None, false, progress.variant)
        };
        Some(BattleSample {
            run: self.selected.path.clone(),
            attempt: self.watch_node,
            index: usize::MAX,
            path: progress.path.clone(),
            sha256: None,
            live: Some(ordinal),
            walking: data::walking_live_stage(stage) || self.trainer_for(&self.selected) == Some("walking"),
            reinforcement: battle_check || battle_probe || matches!(stage.as_str(), "rl_walk" | "rl_verify" | "rl_battle"),
            walking_goal: progress.walking_goal,
            candidate_side: progress.side.as_deref().and_then(battle_side).or_else(|| {
                let (side, _) = progress.label.split_once(" · ")?;
                battle_side(side)
            }),
            team_role: if battle_probe { Some("пробная тактика") }
                else { (progress.stage == "seeded_verify" && self.forecast_breadth_training()).then_some("Модель") },
            rules_control: (battle_check || battle_probe) && progress.candidate.as_deref() == Some("rules"),
            probe: None,
            opening_choice: progress.opening_choice.clone(),
            tactical_decisions: progress.tactical_decisions.clone(),
            tactic_titles: self.selected.manifest.as_ref().map(|m| m.parameters.tactics.clone()).unwrap_or_default(),
            label: progress.label.clone(),
            context,
            league: false,
            verification: matches!(stage.as_str(), "seeded_verify" | "rl_verify"),
            follow,
            campaign: None,
        })
    }

    fn current_live_sample(&self) -> Option<BattleSample> {
        self.latest_broadcast(false)
    }

    fn rolling_live(&self) -> bool {
        self.active_stage().is_some_and(|stage| stage.continuous_live)
            || self.selected.active_stage == "rl_battle"
                && self.manifest_for(&self.selected).is_some_and(|manifest|
                    manifest.parameters.continuous_live == Some(true))
    }

    fn latest_broadcast(&self, allow_finished: bool) -> Option<BattleSample> {
        let empty = std::collections::BTreeSet::new();
        self.latest_broadcast_matching(allow_finished, None, &empty)
    }

    fn latest_broadcast_matching(
        &self,
        allow_finished: bool,
        cadence: Option<WatchCadence>,
        skipped_live: &std::collections::BTreeSet<PathBuf>,
    ) -> Option<BattleSample> {
        if self.selected.status.is_some()
            || self.selected.activity == data::Activity::Stale
            || self.watched_attempt_stopped()
        {
            return None;
        }
        let step_filter = match cadence {
            Some(WatchCadence::Every(n)) if n > 1 => Some(n as usize),
            Some(WatchCadence::All) | Some(WatchCadence::Every(_)) | None => None,
            _ => return None,
        };
        for (&ordinal, progress) in self.selected.live_attempts.iter().rev() {
            if !self.selected.active_stage.is_empty() && progress.stage != self.selected.active_stage {
                continue;
            }
            if step_filter.is_some_and(|n| ordinal != 1 && !ordinal.is_multiple_of(n)) {
                continue;
            }
            if !allow_finished && progress.end_hash.is_some() {
                return None;
            }
            let Some(sample) = self.live_sample(ordinal, true) else {
                continue;
            };
            if self.bad_first_attempts.contains(&sample.path) || skipped_live.contains(&sample.path) {
                continue;
            }
            return Some(sample);
        }
        None
    }

    fn sealed_live_artifact(&self, ordinal: usize, progress: &data::LiveAttempt) -> Option<usize> {
        let direct = progress.path.with_file_name(format!("attempt-{ordinal:08}.rtsr"));
        if let Some(index) = self
            .battle_samples(false)
            .rev()
            .find(|&index| self.selected.artifacts[index].0 == direct)
        {
            return Some(index);
        }
        if progress.stage == "rl_verify" && progress.step > 0 {
            let course = (progress.step - 1) as usize;
            let expected_role = if progress.label.starts_with("Обычные правила · ") {
                "rules"
            } else {
                "candidate"
            };
            return self.battle_samples(false).rev().find(|&index| {
                let artifact = &self.selected.artifacts[index];
                artifact.2 == "rl_verify"
                    && self.selected.attempts.get(&artifact.0).is_some_and(|metadata| {
                        metadata.course == Some(course)
                            && metadata.candidate.as_deref() == Some(expected_role)
                    })
            });
        }
        None
    }

    fn live_entry(&self) -> Option<BattleSample> {
        self.latest_broadcast(self.rolling_live()).or_else(|| {
            if self.contact_broadcast() {
                let index = self.cadence_indexes(WatchCadence::All).rev()
                    .find(|&index| !self.bad_first_attempts.contains(&self.selected.artifacts[index].0))?;
                return self.battle_sample(index, self.contact_can_follow());
            }
            if self.selected.status.is_some() || self.selected.activity != data::Activity::Recent
                || !matches!(self.selected.active_stage.as_str(), "rl_walk" | "rl_verify" | "rl_battle")
                || self.watched_attempt_stopped()
            {
                return None;
            }
            let (&ordinal, progress) = self.selected.live_attempts.last_key_value()?;
            if progress.end_hash.is_none() || progress.stage != self.selected.active_stage
                || data::walking_live_stage(&progress.stage) && progress.commands.is_none()
            {
                return None;
            }
            self.sealed_live_artifact(ordinal, progress)
                .and_then(|index| self.battle_sample(index, true))
        })
    }

    fn campaign_sample(&self, index: usize) -> Option<BattleSample> {
        let archive = self.selected_campaign()?;
        let artifact = self.campaign_details.as_ref()?.replays.get(index)?;
        Some(BattleSample {
            run: archive.path.clone(),
            attempt: Some(campaign::NodeAttempt { node: artifact.node, attempt: artifact.attempt }),
            index,
            path: artifact.relative_path().into(),
            sha256: None,
            live: None,
            walking: artifact.walking.is_some(),
            reinforcement: artifact.walking.is_some(),
            walking_goal: artifact.walking.as_ref().map(|walking| walking.goal),
            candidate_side: artifact.side.as_deref().and_then(battle_side),
            team_role: None,
            rules_control: artifact.role() == Some(campaign::ReplayRole::Rules),
            probe: None,
            opening_choice: None,
            tactical_decisions: Vec::new(),
            tactic_titles: artifact.comparison.as_ref().map(|pair| {
                pair.tactics.iter().map(|title| data::TacticTitle { title: title.clone() }).collect()
            }).unwrap_or_default(),
            label: artifact.label.clone(),
            context: artifact.score_label.as_ref().map_or_else(String::new, |score| format!("Итоговый балл {score}")),
            league: false,
            verification: artifact.walking.is_some(),
            follow: false,
            campaign: Some(artifact.clone()),
        })
    }

    fn campaign_counterpart(&self, current: &campaign::ReplayArtifact) -> Option<usize> {
        let archive = &self.campaign_details.as_ref()?.replays;
        if !archive.contains(current) {
            return None;
        }
        let mut matches = archive.iter().enumerate().filter(|(_, other)| current.is_counterpart(other));
        let (index, _) = matches.next()?;
        matches.next().is_none().then_some(index)
    }

    fn probe_metadata(&self, index: usize) -> Option<&data::AttemptMetadata> {
        let artifact = self.selected.artifacts.get(index)?;
        let metadata = self.selected.attempts.get(&artifact.0)?;
        ((artifact.2 == "battle_probes" || self.tactic_probe_run() && artifact.2 == "prepare")
            && artifact.4 == "battle-attempt"
            && metadata.arena.as_ref().is_some_and(|arena| !arena.is_empty())
            && metadata.side.as_deref().and_then(battle_side).is_some()
            && metadata.tactic_probe_tick.is_some()
            && matches!(metadata.candidate.as_deref(), Some("probe" | "rules"))
            && super::replay_digest::parse_hex(&metadata.sha256).is_some()).then_some(metadata)
    }

    fn tactic_probe_run(&self) -> bool {
        self.manifest_for(&self.selected).is_some_and(|manifest| manifest.profile == TACTIC_PROBE_PROFILE)
    }

    fn reflection_check(&self) -> bool {
        self.manifest_for(&self.selected).is_some_and(|manifest| {
            manifest.trainer == "walking" && manifest.profile == REFLECTION_CHECK_PROFILE
        })
    }

    fn local_counterpart(&self, sample: &BattleSample) -> Option<usize> {
        if let Some(index) = self.probe_counterpart(sample) {
            return Some(index);
        }
        if !sample.verification || sample.live() || sample.run != self.selected.path || sample.attempt != self.watch_node {
            return None;
        }
        let current = self.selected.attempts.get(&sample.path)?;
        let role = current.candidate.as_deref()?;
        let mut pairs = self.battle_samples(false).filter(|&index| {
            if index == sample.index {
                return false;
            }
            let Some(artifact) = self.selected.artifacts.get(index) else {
                return false;
            };
            let Some(other) = self.selected.attempts.get(&artifact.0) else {
                return false;
            };
            let Some(other_role) = other.candidate.as_deref() else {
                return false;
            };
            if other_role == role {
                return false;
            }
            if sample.walking {
                artifact.4 == "walking-check" && current.course.is_some() && current.course == other.course
            } else {
                artifact.2 == "seeded_verify"
                    && current.arena.is_some()
                    && current.side.is_some()
                    && current.arena == other.arena
                    && current.side == other.side
            }
        });
        let index = pairs.next()?;
        pairs.next().is_none().then_some(index)
    }

    fn probe_counterpart(&self, sample: &BattleSample) -> Option<usize> {
        let probe = sample.probe.as_ref()?;
        if sample.run != self.selected.path || sample.attempt != self.watch_node {
            return None;
        }
        let counterpart = if sample.rules_control { "probe" } else { "rules" };
        let mut pairs = self.battle_samples(false).filter(|&index| {
            index != sample.index && self.probe_metadata(index).is_some_and(|metadata| {
                metadata.candidate.as_deref() == Some(counterpart)
                    && metadata.arena.as_deref() == Some(probe.arena.as_str())
                    && metadata.side.as_deref().and_then(battle_side) == Some(probe.side)
                    && metadata.tactic_probe_tick == Some(probe.tick)
            })
        });
        let index = pairs.next()?;
        pairs.next().is_none().then_some(index)
    }

    fn sample_source(&self, current: &BattleSample, index: usize) -> Option<ReplaySource> {
        if current.campaign.is_some() {
            self.campaign_sample(index)?
                .campaign
                .map(|recording| ReplaySource::Campaign(recording, false))
        } else {
            self.battle_sample(index, current.follow)
                .map(ReplaySource::Battle)
        }
    }

    fn choose_battle_sample(&mut self, index: usize, follow: bool) -> Result<(), String> {
        if self.replay_load.is_none() {
            let recording = self.battle_sample(index, follow).ok_or("Дуэль больше не доступна")?;
            self.pending_replay = Some(ReplaySource::Battle(recording));
        }
        Ok(())
    }

    fn adjacent_battle_sample(&self, current: &BattleSample, action: WatchAction) -> Option<usize> {
        if current.campaign.is_some() {
            let total = self.campaign_details.as_ref()?.replays.len();
            return match action {
                WatchAction::Previous => current.index.checked_sub(1),
                WatchAction::Next => (current.index + 1 < total).then_some(current.index + 1),
                WatchAction::Latest => (current.index > 0 && total > 0).then_some(0),
                _ => None,
            };
        }
        if self.selected.path != current.run {
            return None;
        }
        let mut samples = self.battle_samples(current.league);
        match action {
            WatchAction::Previous => samples.take_while(|&index| index < current.index).last(),
            WatchAction::Next => samples.find(|&index| index > current.index),
            WatchAction::Latest => samples.last().filter(|&index| index != current.index),
            _ => None,
        }
    }

    fn new(font: TextFont) -> Self {
        let repo = repo();
        let looplab_connection: LoopLabConnection = repo
            .as_ref()
            .and_then(|repo| fs::read(repo.join("out/looplab/connection.json")).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let root = std::env::var_os("RTS_ML_RUNS")
            .map(PathBuf::from)
            .map(|path| std::path::absolute(&path).unwrap_or(path))
            .or_else(|| repo.as_ref().map(|repo| repo.join("out/ml-lab")));
        let external_root = std::env::var_os("RTS_LOOPLAB_RUNS")
            .filter(|value| !value.is_empty())
            .or_else(|| std::env::var_os("LOOPLAB_RUN_ROOT").filter(|value| !value.is_empty()))
            .map(PathBuf::from)
            .or_else(|| looplab_connection.run_root.clone())
            .map(|path| std::path::absolute(&path).unwrap_or(path))
            .or_else(|| repo.as_ref().map(|repo| repo.join("out/looplab/runs")));
        let trainers = data::catalog();
        Self {
            font,
            repo,
            root,
            external_root,
            looplab_connection,
            trainer: trainers
                .iter()
                .position(|trainer| trainer.id == "battle")
                .unwrap_or(0),
            trainers,
            full: false,
            motor: false,
            settings: false,
            launch_parameters: false,
            history_open: false,
            details_open: false,
            budget: [None; 4],
            number_edit: None,
            number_error: None,
            use_looplab: false,
            walking_reinforcement: false,
            battle_reinforcement: false,
            run_filter: RunFilter::All,
            options: BTreeMap::new(),
            history: Vec::new(),
            run_list_revision: 0,
            campaign_detail_revision: 0,
            history_page: 0,
            selected: Run::default(),
            pinned: None,
            comparison: comparison::Selection::default(),
            spatial: spatial::Stage::default(),
            spatial_follow: false,
            spatial_versions: [None; 2],
            pending_battle: None,
            pending_replay: None,
            replay_load: None,
            open_result: Mutex::default(),
            child: None,
            looplab: None,
            looplab_url: None,
            launched_campaign: None,
            stop_request: None,
            stop_receipt: None,
            auto_watch: false,
            awaiting_broadcast: false,
            bad_first_attempts: Default::default(),
            bad_first_checks: Vec::new(),
            watch_campaign: None,
            watch_node: None,
            campaigns_open: false,
            campaigns: Vec::new(),
            campaigns_error: None,
            campaign_page: 0,
            campaign_replay_page: 0,
            campaign_id: None,
            campaign_details: None,
            campaign_history: None,
            last_campaign_scan: None,
            child_exits: BTreeMap::new(),
            confirm_stop: None,
            stopping: false,
            tab: Tab::Curves,
            course: None,
            course_recordings_only: false,
            course_point: None,
            stage: None,
            metric: None,
            chart_step: None,
            generation: None,
            candidate: None,
            candidate_recording_page: 0,
            candidate_page: 0,
            opponent: None,
            match_detail: None,
            page: 0,
            notice: String::new(),
            scan: Mutex::default(),
            last_poll: None,
            last_history: None,
            fixture: false,
            fixture_focus: false,
            fixture_stop_requested: false,
        }
    }

    fn selected_campaign(&self) -> Option<&campaign::Campaign> {
        self.campaigns
            .iter()
            .find(|campaign| Some(&campaign.id) == self.campaign_id.as_ref())
    }

    fn watching_selected_campaign(&self) -> bool {
        self.watch_campaign.is_some() && self.watch_campaign == self.campaign_id
    }

    fn campaign_url(&self, id: &str) -> Option<String> {
        let base = self.looplab_base_url();
        base.as_deref()
            .or(self.looplab_url.as_deref())
            .map(|base| campaign::url(base, id))
    }

    fn looplab_base_url(&self) -> Option<String> {
        std::env::var("LOOPLAB_HARNESS_URL")
            .ok()
            .filter(|url| !url.is_empty())
            .or_else(|| self.looplab_connection.url.clone())
    }

    fn reset_view(&mut self, path: PathBuf) {
        self.selected = Run { path, ..default() };
        if matches!(self.tab, Tab::Courses | Tab::Unseen)
            || self.tab == Tab::Campaign && !self.watching_selected_campaign()
        {
            self.tab = Tab::Curves;
        }
        self.confirm_stop = None;
        self.awaiting_broadcast = false;
        self.bad_first_attempts.clear();
        self.bad_first_checks.clear();
        self.reset_motion_selection();
        self.reset_selection();
        self.comparison = comparison::Selection::default();
        self.last_poll = None;
    }

    fn reset_selection(&mut self) {
        self.course = None;
        self.course_recordings_only = false;
        self.course_point = None;
        self.stage = None;
        self.metric = None;
        self.chart_step = None;
        self.generation = None;
        self.candidate = None;
        self.candidate_page = 0;
        self.opponent = None;
        self.match_detail = None;
        self.page = 0;
    }

    fn start(&mut self) -> Result<(), String> {
        self.start_with(|repo| {
            let python = std::env::var_os("RTS_ML_PYTHON").unwrap_or_else(|| {
                let local = repo.join(if cfg!(windows) {
                    ".venv-ml/Scripts/python.exe"
                } else {
                    ".venv-ml/bin/python"
                });
                if local.is_file() {
                    local.into_os_string()
                } else {
                    OsString::from(if cfg!(windows) { "python" } else { "python3" })
                }
            });
            Command::new(python)
        })
    }

    fn start_with(
        &mut self,
        command: impl FnOnce(&Path) -> Command + Send + 'static,
    ) -> Result<(), String> {
        if self.child.is_some() {
            return Err("Дождитесь окончания локального прогона или остановите его".into());
        }
        let reinforcement = self.reinforcement();
        if !reinforcement {
            self.validate_launch_rules()?;
        }
        let repo = self
            .repo
            .clone()
            .ok_or("Папка проекта с scripts/ml-lab.py не найдена")?;
        let root = self.root.clone().ok_or("Папка прогонов недоступна")?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let trainer = self.trainers[self.trainer].id.clone();
        let name = if reinforcement { format!("{trainer}-rl") } else { trainer.clone() };
        let path = root.join(format!("{name}-{}-{stamp}", std::process::id()));
        let mut args: Vec<OsString> = if reinforcement {
            vec![format!("run-{name}").into()]
        } else {
            vec!["run".into(), trainer.clone().into()]
        };
        args.extend([
            "--profile".into(), if self.full { "full" } else { "quick" }.into(),
            "--run-dir".into(), path.clone().into_os_string(),
        ]);
        if !reinforcement {
            if self.motor && trainer == "navigation" {
                args.push("--tune-motor".into());
            }
            for (flag, value) in ["--epochs", "--generations", "--population", "--threads"]
                .into_iter()
                .zip(self.budget)
            {
                if let Some(value) = value {
                    args.extend([flag.into(), value.to_string().into()]);
                }
            }
            for (name, value) in &self.options {
                args.extend(["--set".into(), format!("{name}={}", value.argument()).into()]);
            }
        } else if let Some(threads) = self.budget[3] {
            args.extend(["--threads".into(), threads.clamp(1, 4).to_string().into()]);
        }
        let worker_path = path.clone();
        let (stop, stop_requests) = mpsc::channel();
        let (updates, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("local-ml-trainer".into())
            .spawn(move || {
                let result = launch_local_trainer(root, repo, args, command)
                    .and_then(|child| monitor_local_trainer(child, &worker_path, stop_requests, &updates));
                let _ = updates.send(LocalTrainerUpdate::Finished(result));
            })
            .map_err(|error| error.to_string())?;
        self.cancel_replay_load();
        self.reset_view(path.clone());
        self.watch_node = None;
        self.tab = Tab::Curves;
        self.details_open = true;
        self.settings = false;
        self.child = Some(LocalTrainer { path, trainer, stop, updates: Mutex::new(receiver) });
        self.watch_campaign = None;
        self.auto_watch = false;
        self.stopping = false;
        self.last_history = None;
        self.notice.clear();
        Ok(())
    }

    fn start_looplab_command(
        &self,
        operation: LoopLabCommand,
        args: Vec<OsString>,
    ) -> Result<PendingLoopLab, String> {
        let repo = self.repo.clone().ok_or("Папка проекта с scripts/ml_lab_looplab.py не найдена")?;
        let connection = LoopLabConnection {
            run_root: self.external_root.clone(),
            url: self.looplab_base_url(),
            training_python: self.looplab_connection.training_python.clone(),
        };
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("looplab-command".into())
            .spawn(move || {
                let result = invoke_looplab(&repo, connection, operation, &args);
                let _ = sender.send(result);
            })
            .map_err(|error| error.to_string())?;
        Ok(Mutex::new(receiver))
    }

    fn start_looplab(&mut self) -> Result<(), String> {
        if self.reinforcement() {
            return Err("Обучение с подкреплением доступно в локальном режиме".into());
        }
        if self.looplab.is_some() {
            return Err("Запуск Loop Lab уже выполняется".into());
        }
        self.validate_launch_rules()?;
        let mut args = vec![
            self.trainers[self.trainer].id.clone().into(),
            "--profile".into(),
            if self.full { "full" } else { "quick" }.into(),
        ];
        if self.motor && self.trainers[self.trainer].id == "navigation" {
            args.extend(["--set".into(), "tune_motor=true".into()]);
        }
        for (name, value) in ["epochs", "generations", "population", "threads"]
            .into_iter()
            .zip(self.budget)
        {
            if let Some(value) = value {
                args.extend(["--set".into(), format!("{name}={value}").into()]);
            }
        }
        for (name, value) in &self.options {
            args.extend(["--set".into(), format!("{name}={}", value.argument()).into()]);
        }
        let pending = self.start_looplab_command(LoopLabCommand::Start, args).map_err(|e| {
            format!("Loop Lab не запустился: {e}. Проверьте RTS_LOOPLAB_PYTHON и looplab[ui]")
        })?;
        self.cancel_replay_load();
        self.looplab = Some(pending);
        self.launched_campaign = None;
        self.stop_receipt = None;
        self.confirm_stop = None;
        self.watch_campaign = None;
        self.watch_node = None;
        if self.tab == Tab::Campaign {
            self.select_tab(Tab::Curves);
        }
        self.auto_watch = false;
        self.notice = "Запускаю обучение в LoopLab…".into();
        Ok(())
    }

    fn tick_looplab(&mut self) -> bool {
        let Some(reply) = poll_looplab(&mut self.looplab) else {
            return false;
        };
        let LoopLabReply { status, report } = match reply {
            Ok(reply) => reply,
            Err(error) => {
                self.auto_watch = false;
                self.notice = format!("Loop Lab не запустился: {error}. Подробности: out/looplab.");
                return true;
            }
        };
        match report {
            Ok(report) => {
                let (url, message) = looplab_launch(&report);
                self.looplab_url = url.or(self.looplab_url.take());
                if let Some(launched) =
                    submitted_run(&report).filter(|_| status.success() && self.external_root.is_some())
                {
                    self.reset_view(PathBuf::new());
                    self.watch_node = None;
                    self.watch_campaign = Some(launched.id.clone());
                    self.campaign_id = Some(launched.id.clone());
                    self.launched_campaign = Some(launched);
                    self.campaign_details = None;
                    self.campaign_history = None;
                    self.campaign_replay_page = 0;
                    self.last_campaign_scan = None;
                    self.details_open = false;
                    self.campaigns_open = true;
                    self.run_filter = RunFilter::LoopLab;
                    self.settings = false;
                    self.last_history = None;
                    self.last_poll = None;
                } else {
                    self.auto_watch = false;
                }
                self.notice = if status.success() {
                    message
                } else {
                    format!("{message} Подробности: out/looplab.")
                };
            }
            Err(error) => {
                self.auto_watch = false;
                self.notice =
                    format!("Loop Lab завершился ({status}): {error}. Подробности: out/looplab.");
            }
        }
        true
    }

    fn stop_target(&self) -> Option<StopTarget> {
        if let Some(child) = &self.child {
            if child.path == self.selected.path && !self.stopping {
                return Some(StopTarget::Local(child.path.clone()));
            }
        }
        let launched = self.launched_campaign.as_ref()?;
        if self.stop_request.is_some()
            || self.watch_campaign.as_ref() != Some(&launched.id)
            || self.campaign_id.as_ref() != Some(&launched.id)
        {
            return None;
        }
        let active = self.campaign_details.as_ref()?.active_attempt?;
        if self.stop_receipt.as_ref().is_some_and(|(id, attempt)| id == &launched.id && *attempt == active) {
            return None;
        }
        Some(StopTarget::LoopLab {
            id: launched.id.clone(),
            generation: launched.generation.clone()?,
            attempt: active,
        })
    }

    fn watched_attempt_stopped(&self) -> bool {
        let Some(id) = self.watch_campaign.as_ref().filter(|id| self.campaign_id.as_ref() == Some(id)) else {
            return false;
        };
        let observed = self.campaign_details.as_ref().and_then(|details| details.last_abort);
        let receipt = self.stop_receipt.as_ref().filter(|(run, _)| run == id).map(|(_, attempt)| *attempt);
        receipt.or(observed).is_some_and(|stopped| {
            self.watch_node.is_none_or(|node| stopped == node)
                && self.campaign_details.as_ref().is_none_or(|details| {
                    details.latest_attempt.is_none_or(|latest| stopped == latest)
                        && details.active_attempt.is_none_or(|active| stopped == active)
                })
        })
    }

    fn stop_confirmed(&mut self) -> Result<(), String> {
        let Some(confirmed) = self.confirm_stop.take() else {
            return Ok(());
        };
        if self.stop_target().as_ref() != Some(&confirmed) {
            return Err("Активная попытка сменилась. Подтвердите остановку ещё раз.".into());
        }
        match confirmed {
            StopTarget::Local(_) => {
                self.child.as_ref().unwrap().stop.send(())
                    .map_err(|_| "Локальный тренер уже завершился")?;
                self.stopping = true;
                self.notice.clear();
            }
            StopTarget::LoopLab { id, generation, attempt } => {
                let key = format!("rts-vox-stop:{generation}:{}:{}", attempt.node, attempt.attempt);
                let args = vec![
                    id.into(),
                    "--generation".into(), generation.into(),
                    "--node-id".into(), attempt.node.to_string().into(),
                    "--attempt".into(), attempt.attempt.to_string().into(),
                    "--key".into(), key.into(),
                ];
                let pending = self.start_looplab_command(LoopLabCommand::Stop, args)
                    .map_err(|error| format!("Не удалось запросить остановку LoopLab: {error}"))?;
                self.stop_request = Some(pending);
                self.notice = format!("Останавливаю узел LoopLab №{}…", attempt.node);
            }
        }
        self.auto_watch = false;
        Ok(())
    }

    fn tick_looplab_stop(&mut self) -> bool {
        let Some(reply) = poll_looplab(&mut self.stop_request) else {
            return false;
        };
        let LoopLabReply { status, report } = match reply {
            Ok(reply) => reply,
            Err(error) => {
                self.notice = format!("Не удалось запросить остановку LoopLab: {error}");
                self.last_campaign_scan = None;
                return true;
            }
        };
        self.notice = if let Ok(value) = report {
            if status.success() && value["ok"].as_bool() == Some(true) {
                match (value["run_id"].as_str(), value["node_id"].as_u64(), value["attempt"].as_u64()) {
                    (Some(run), Some(node), Some(attempt)) => {
                        if matches!(value["command_status"].as_str(), Some("succeeded" | "noop")) {
                            self.stop_receipt = Some((run.into(), campaign::NodeAttempt { node, attempt }));
                            format!("LoopLab подтвердил остановку узла №{node}")
                        } else {
                            format!("LoopLab принял запрос остановки узла №{node}")
                        }
                    }
                    _ => "В ответе LoopLab отсутствует номер остановленной попытки".into(),
                }
            } else {
                value["error"].as_str().unwrap_or("LoopLab не подтвердил остановку").into()
            }
        } else {
            format!("Нет отчёта об остановке LoopLab ({status}). Подробности: out/looplab.")
        };
        self.last_campaign_scan = None;
        self.last_poll = None;
        true
    }

    fn tick_child(&mut self) -> bool {
        let Some(child) = &mut self.child else {
            return false;
        };
        let update = match child.updates.get_mut().unwrap().try_recv() {
            Ok(update) => update,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => LocalTrainerUpdate::Finished(Err(
                "Не получен результат от локального тренера".into(),
            )),
        };
        match update {
            LocalTrainerUpdate::Finished(result) => {
                let path = self.child.take().unwrap().path;
                if self.selected.path == path {
                    self.selected.caught_up = false;
                }
                match result {
                    Ok(exit) => {
                        self.child_exits.insert(path, exit);
                    }
                    Err(error) => {
                        self.auto_watch = false;
                        self.notice = error;
                    }
                }
                self.confirm_stop = None;
                self.stopping = false;
                self.last_poll = None;
                self.last_history = None;
                true
            }
            LocalTrainerUpdate::StopFailed(error) => {
                self.notice = format!("Не удалось запросить остановку: {error}");
                self.stopping = false;
                true
            }
            LocalTrainerUpdate::WaitFailed(error) => {
                let notice = format!("Не удалось прочитать статус Python: {error}");
                let changed = self.notice != notice;
                self.notice = notice;
                changed
            }
        }
    }

    fn poll(&mut self) -> bool {
        let opened = self.open_result.get_mut().unwrap();
        let mut file_notice = false;
        match opened.as_ref().map(Receiver::try_recv) {
            Some(Ok(result)) => {
                *opened = None;
                if let Err(error) = result {
                    self.notice = error;
                    file_notice = true;
                }
            }
            Some(Err(TryRecvError::Disconnected)) => *opened = None,
            _ => {}
        }
        let scan = self.scan.get_mut().unwrap();
        let update = match scan.as_ref().map(Receiver::try_recv) {
            Some(Ok(delta)) => {
                *scan = None;
                Some(delta)
            }
            Some(Err(TryRecvError::Disconnected)) => {
                *scan = None;
                None
            }
            _ => None,
        };
        let changed = update.is_some_and(|update| self.apply_scan(update));
        self.start_scan(Instant::now());
        changed || file_notice
    }

    fn start_scan(&mut self, now: Instant) {
        let scan = self.scan.get_mut().unwrap();
        if scan.is_none()
            && self
                .last_poll
                .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(250))
        {
            self.last_poll = Some(now);
            let root = self.root.clone().filter(|_| {
                self.last_history
                    .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(2))
            });
            if root.is_some() {
                self.last_history = Some(now);
            }
            let external = self.external_root.clone();
            let campaign_root = external.clone().filter(|_| {
                (self.history_open || self.campaigns_open || self.watch_campaign.is_some())
                    && self
                        .last_campaign_scan
                        .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(2))
            });
            let watch_campaign = self.watch_campaign.clone();
            let campaign_id = self.campaign_id.clone();
            let requested_page = self.campaign_replay_page;
            let mut campaign_history = campaign_root.as_ref()
                .and_then(|_| self.campaign_history.take())
                .unwrap_or_default();
            let repo = self.repo.clone();
            if campaign_root.is_some() {
                self.last_campaign_scan = Some(now);
            }
            let selected = (!self.selected.path.as_os_str().is_empty()).then(|| {
                (
                    self.selected.path.clone(),
                    self.selected.cursor,
                    self.selected.manifest.is_none()
                        || (self.selected.status.is_none()
                            && self.selected.activity == data::Activity::Recent),
                )
            });
            let pinned = self
                .pinned
                .as_ref()
                .map(|run| {
                    (
                        run.path.clone(),
                        run.cursor,
                        run.manifest.is_none()
                            || (run.status.is_none() && run.activity == data::Activity::Recent),
                    )
                });
            if root.is_some() || selected.is_some() || pinned.is_some() || campaign_root.is_some() {
                let (sender, receiver) = mpsc::channel();
                *scan = Some(receiver);
                let with_log = self.tab == Tab::Reports;
                std::thread::spawn(move || {
                    let campaigns = campaign_root
                        .as_deref()
                        .map(|root| campaign::list(root, repo.as_deref()));
                    let campaign_details = campaigns
                        .as_ref()
                        .and_then(|result| result.as_ref().ok())
                        .and_then(|items| {
                            items
                                .iter()
                                .find(|item| Some(&item.id) == campaign_id.as_ref())
                                .or_else(|| items.first())
                        })
                        .map(|item| {
                            let page = if campaign_id.as_ref() == Some(&item.id) { requested_page } else { 0 };
                            let details = campaign_history.scan(item, page);
                            CampaignScan { id: item.id.clone(), requested_page: page, details, history: campaign_history }
                        });
                    let watch_node = watch_campaign.and_then(|id| {
                        let root = external.as_ref()?.join(&id);
                        let (attempt, path) = campaign::latest_run(&root)?;
                        let latest = campaign_details.as_ref()
                            .filter(|result| result.id == id)
                            .and_then(|result| result.details.latest_attempt);
                        // A reset may be visible before the runner replaces the old directory.
                        latest.is_none_or(|latest| latest.node != attempt.node || latest <= attempt)
                            .then_some((id, attempt, path))
                    });
                    let _ = sender.send(Scan {
                        campaigns,
                        campaign_details,
                        watch_node,
                        history: root.map(|root| match external {
                            Some(external) => data::history_with_external(&root, &external),
                            None => data::history(&root),
                        }),
                        selected: selected.map(|(path, offset, need_manifest)| {
                            data::read_delta(path, offset, with_log, need_manifest)
                        }),
                        pinned: pinned.map(|(path, offset, need_manifest)| {
                            data::read_delta(path, offset, false, need_manifest)
                        }),
                    });
                });
            }
        }
    }

    fn apply_scan(&mut self, update: Scan) -> bool {
        let mut changed = false;
        let mut switched_attempt = false;
        if let Some((id, attempt, path)) = update.watch_node {
            if self.watch_campaign.as_ref() == Some(&id)
                && self.watch_node.is_none_or(|current| attempt > current)
            {
                self.watch_node = Some(attempt);
                self.reset_view(path);
                switched_attempt = true;
                changed = true;
            }
        }
        if let Some(result) = update.campaigns {
            match result {
                Ok(campaigns) => {
                    if self.campaigns_error.take().is_some() || self.campaigns != campaigns {
                        self.campaigns = campaigns;
                        self.run_list_revision = self.run_list_revision.wrapping_add(1);
                        changed = true;
                    }
                    if self.campaign_id.is_none() {
                        self.campaign_id = self.campaigns.first().map(|item| item.id.clone());
                        self.campaign_details = None;
                        self.campaign_replay_page = 0;
                        self.cancel_replay_load();
                    }
                    self.campaign_page = self
                        .campaign_page
                        .min(self.campaigns.len().saturating_sub(1) / view::CAMPAIGN_PAGE);
                }
                Err(error) => {
                    let message = error.to_string();
                    if self.campaigns_error.as_ref() != Some(&message) {
                        self.campaigns_error = Some(message);
                        self.run_list_revision = self.run_list_revision.wrapping_add(1);
                        changed = true;
                    }
                }
            }
        }
        if let Some(result) = update.campaign_details {
            if self.campaign_id.as_ref() == Some(&result.id) {
                self.campaign_history = Some(result.history);
                if result.details.loading || self.campaign_replay_page != result.requested_page {
                    self.last_campaign_scan = None;
                }
                if self.campaign_replay_page == result.requested_page {
                    if !result.details.loading {
                        self.campaign_replay_page = result.details.replay_page;
                    }
                    if self.campaign_details.as_ref() != Some(&result.details) {
                        self.campaign_details = Some(result.details);
                        self.campaign_detail_revision = self.campaign_detail_revision.wrapping_add(1);
                        changed = true;
                    }
                }
            }
        }
        match update.history {
            Some(Ok(history)) if history != self.history => {
                self.history = history;
                self.run_list_revision = self.run_list_revision.wrapping_add(1);
                self.history_page = self
                    .history_page
                    .min(self.local_runs().count().saturating_sub(1) / view::HISTORY_PAGE);
                changed = true;
                if self.selected.path.as_os_str().is_empty() && self.watch_campaign.is_none() {
                    if let Some(entry) = self.history.first() {
                        if !self.settings {
                            if let Some(index) = self
                                .trainers
                                .iter()
                                .position(|trainer| trainer.id == entry.manifest.trainer)
                            {
                                self.trainer = index;
                            }
                        }
                        self.reset_view(entry.path.clone());
                    }
                }
            }
            Some(Err(e)) => {
                let notice = format!("История прогонов недоступна: {e}");
                changed = self.notice != notice;
                self.notice = notice;
            }
            _ => {}
        }
        if let Some(delta) = update.selected.filter(|_| !switched_attempt) {
            let restarted = delta.restarted;
            if apply(&mut self.selected, delta, self.tab == Tab::Reports) {
                changed = true;
                if restarted {
                    self.child_exits.remove(&self.selected.path);
                    self.reset_motion_selection();
                    self.reset_selection();
                    if self
                        .comparison
                        .source
                        .as_ref()
                        .is_some_and(|source| source.column == 0)
                    {
                        self.comparison.source = None;
                    }
                }
            }
        }
        if let Some((pinned, delta)) = self.pinned.as_mut().zip(update.pinned) {
            let restarted = delta.restarted;
            if apply(pinned, delta, false) {
                changed = true;
                if restarted
                    && self
                        .comparison
                        .source
                        .as_ref()
                        .is_some_and(|source| source.column == 1)
                {
                    self.comparison.source = None;
                }
            }
        }
        changed |= self.refresh_spatial();
        changed
    }

    fn select_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.page = 0;
        self.candidate = None;
        self.opponent = None;
        self.match_detail = None;
        if tab == Tab::Reports {
            self.last_poll = None;
        }
    }

    fn pin_table_generation(&mut self) {
        if self.generation.is_none() && matches!(self.tab, Tab::Population | Tab::Matches) {
            self.generation = view::generation(self).map(|(key, _)| key.clone());
        }
    }

    fn budget_default(&self) -> &data::Profile {
        let trainer = &self.trainers[self.trainer];
        if self.full {
            &trainer.full
        } else {
            &trainer.quick
        }
    }

    fn configuring(&self) -> bool {
        if self.child.is_some() || self.looplab.is_some() || self.stop_request.is_some() {
            return false;
        }
        if self.watch_campaign.is_none() || self.watched_attempt_stopped() {
            return true;
        }
        self.campaign_details.as_ref().map_or_else(
            || self.selected.status.is_some(),
            |details| details.finished || details.active_attempt.is_none()
                && (self.selected.status.is_some() || details.last_event == Some("Ошибка оценки кандидата")),
        )
    }

    fn budget_value(&self, index: usize) -> u32 {
        let profile = self.budget_default();
        self.budget[index].unwrap_or_else(|| {
            [
                profile.epochs,
                profile.generations[0],
                profile.population,
                2,
            ][index]
        })
    }

    fn reset_parameters(&mut self) {
        self.number_edit = None;
        self.number_error = None;
        self.budget = [None; 4];
        self.options.clear();
    }

    fn number_label(&self, field: NumberField) -> String {
        if let Some(edit) = self.number_edit.as_ref().filter(|edit| edit.field == field) {
            return format!("{}│", edit.text);
        }
        match field {
            NumberField::Budget(i) if i == 1 && self.budget[i].is_none() => self
                .budget_default()
                .generations
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(" / "),
            NumberField::Budget(i) => self.budget_value(i).to_string(),
            NumberField::Parameter(i) => self.parameter_display(i),
        }
    }

    fn begin_number_edit(&mut self, field: NumberField) {
        if self
            .number_edit
            .as_ref()
            .is_some_and(|edit| edit.field == field)
        {
            return;
        }
        let text = match field {
            NumberField::Budget(i) => self.budget_value(i).to_string(),
            NumberField::Parameter(i) => self
                .parameter_value(i)
                .map_or_else(String::new, |value| value.display()),
        };
        self.number_error = None;
        self.number_edit = Some(NumberEdit {
            field,
            text,
            replace: true,
        });
    }

    fn commit_number_edit(&mut self) -> Result<(), String> {
        let Some(edit) = self.number_edit.as_ref() else {
            return Ok(());
        };
        let raw = edit.text.trim().replace(',', ".");
        match edit.field {
            NumberField::Budget(i) => {
                let data::BudgetLimit { min, max, .. } = self.budget_limit(i);
                let (min, max) = (*min, *max);
                self.budget[i] = if raw.is_empty() {
                    None
                } else {
                    Some(
                        raw.parse::<u32>()
                            .ok()
                            .filter(|value| (min..=max).contains(value))
                            .ok_or_else(|| format!("Введите целое число от {min} до {max}"))?,
                    )
                };
            }
            NumberField::Parameter(i) => {
                let parameter = &self.trainers[self.trainer].options[i];
                if raw.is_empty() {
                    self.options.remove(&parameter.id);
                } else {
                    let min = parameter.min.unwrap_or(f64::MIN);
                    let max = parameter.max.unwrap_or(f64::MAX);
                    let value = raw
                        .parse::<f64>()
                        .ok()
                        .filter(|value| value.is_finite() && (min..=max).contains(value))
                        .ok_or_else(|| {
                            format!("Значение поля «{}» от {min} до {max}", parameter.label)
                        })?;
                    let value = if parameter.kind == "integer" {
                        data::Value::Integer(raw.parse().map_err(|_| "Введите целое число")?)
                    } else {
                        data::Value::Number(value)
                    };
                    self.options.insert(parameter.id.clone(), value);
                }
            }
        }
        self.number_edit = None;
        self.number_error = None;
        Ok(())
    }

    fn budget_limit(&self, index: usize) -> &data::BudgetLimit {
        &self.trainers[self.trainer].budget_limits[BUDGET_FIELDS[index]]
    }

    fn basic_parameters(&self) -> impl Iterator<Item = usize> + '_ {
        self.trainers[self.trainer].options.iter().enumerate()
            .filter_map(|(index, option)| (option.tier == data::Tier::Basic).then_some(index))
    }

    fn visible_numbers(&self) -> Vec<NumberField> {
        if !self.settings || !self.launch_parameters || self.runs_visible() || !self.configuring()
            || self.reinforcement()
        {
            return Vec::new();
        }
        let options = &self.trainers[self.trainer].options;
        let mut fields = vec![NumberField::Budget(1), NumberField::Budget(2)];
        let is_numeric = |&index: &usize| matches!(options[index].kind.as_str(), "integer" | "number");
        fields.extend(self.basic_parameters().filter(is_numeric).map(NumberField::Parameter));
        for group in data::Group::ORDER {
            fields.extend(self.advanced_budget(group).map(NumberField::Budget));
            fields.extend(self.advanced_parameters(group).filter(is_numeric).map(NumberField::Parameter));
        }
        fields
    }

    fn advanced_budget(&self, group: data::Group) -> impl Iterator<Item = usize> + '_ {
        BUDGET_FIELDS.iter().enumerate().filter_map(move |(index, _)| {
            let limit = self.budget_limit(index);
            (limit.tier == data::Tier::Advanced && limit.group == group).then_some(index)
        })
    }

    fn advanced_parameters(&self, group: data::Group) -> impl Iterator<Item = usize> + '_ {
        self.trainers[self.trainer].options.iter().enumerate().filter_map(
            move |(index, option)| {
                (option.tier == data::Tier::Advanced && option.group == group).then_some(index)
            },
        )
    }

    fn finish_number(&mut self, keep_invalid: bool) -> bool {
        let Some(field) = self.number_edit.as_ref().map(|edit| edit.field) else {
            return true;
        };
        match self.commit_number_edit() {
            Ok(()) => true,
            Err(error) => {
                self.number_error = Some((field, error));
                if !keep_invalid {
                    self.number_edit = None;
                }
                false
            }
        }
    }

    fn step_number(&mut self, direction: f64) {
        let edit = self.number_edit.as_ref().unwrap();
        let (min, max, step, value, integer) = match edit.field {
            NumberField::Budget(i) => {
                let bounds = self.budget_limit(i);
                (
                    f64::from(bounds.min),
                    f64::from(bounds.max),
                    f64::from(bounds.step),
                    Some(f64::from(self.budget_value(i))),
                    true,
                )
            }
            NumberField::Parameter(i) => {
                let parameter = &self.trainers[self.trainer].options[i];
                (
                    parameter.min.unwrap_or(f64::MIN),
                    parameter.max.unwrap_or(f64::MAX),
                    parameter.step.unwrap_or(1.),
                    self.parameter_value(i).and_then(|value| value.number()),
                    parameter.kind == "integer",
                )
            }
        };
        let value = edit
            .text
            .replace(',', ".")
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .or(value)
            .unwrap_or(min);
        let next = (value + step * direction).clamp(min, max);
        let edit = self.number_edit.as_mut().unwrap();
        edit.text = if integer {
            format!("{next:.0}")
        } else {
            format!("{next:.10}")
                .trim_end_matches('0')
                .trim_end_matches('.')
                .into()
        };
        edit.replace = true;
        self.number_error = None;
    }

    fn number_input(&mut self, event: &KeyboardInput, shift: bool, ctrl: bool) -> bool {
        let Some(edit) = self.number_edit.as_mut() else {
            return false;
        };
        if event.state != ButtonState::Pressed {
            return true;
        }
        match event.key_code {
            KeyCode::Enter | KeyCode::NumpadEnter => {
                self.finish_number(true);
            }
            KeyCode::Tab => {
                let field = edit.field;
                let visible = self.visible_numbers();
                if let Some(index) = visible.iter().position(|&item| item == field) {
                    self.finish_number(false);
                    let next = if shift {
                        index + visible.len() - 1
                    } else {
                        index + 1
                    };
                    let prior_error = self.number_error.take();
                    self.begin_number_edit(visible[next % visible.len()]);
                    self.number_error = prior_error;
                }
            }
            KeyCode::Escape => {
                self.number_edit = None;
                self.number_error = None;
            }
            KeyCode::KeyA if ctrl => edit.replace = true,
            KeyCode::ArrowUp | KeyCode::ArrowDown => {
                let sign = if event.key_code == KeyCode::ArrowUp {
                    1.
                } else {
                    -1.
                };
                self.step_number(sign * if shift { 10. } else { 1. });
            }
            KeyCode::Backspace | KeyCode::Delete => {
                if edit.replace || event.key_code == KeyCode::Delete {
                    edit.text.clear();
                    edit.replace = false;
                } else {
                    edit.text.pop();
                }
                self.number_error = None;
            }
            _ => {
                let Some(text) = &event.text else { return true };
                if ctrl
                    || !text
                        .chars()
                        .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-'))
                {
                    return true;
                }
                if edit.replace {
                    edit.text.clear();
                    edit.replace = false;
                }
                if edit.text.len() + text.len() <= 20 {
                    edit.text.push_str(text);
                }
                self.number_error = None;
            }
        }
        true
    }

    fn parameter_value(&self, index: usize) -> Option<data::Value> {
        let parameter = self.trainers[self.trainer].options.get(index)?;
        self.options.get(&parameter.id).cloned().or_else(|| {
            parameter.default_for(if self.full { "full" } else { "quick" })
        })
    }

    fn parameter_display(&self, index: usize) -> String {
        let Some(parameter) = self.trainers[self.trainer].options.get(index) else {
            return String::new();
        };
        match self.parameter_value(index) {
            Some(data::Value::Bool(value)) => if value { "Вкл" } else { "Выкл" }.into(),
            Some(data::Value::Text(value)) => parameter
                .choice_labels
                .get(&value)
                .cloned()
                .unwrap_or(value),
            Some(value) => value.display(),
            None if matches!(parameter.kind.as_str(), "path" | "path_list") => "Не задано · CLI".into(),
            None => "Авто".into(),
        }
    }

    fn effective_parameter_value(&self, name: &str) -> Option<data::Value> {
        let profile = if self.full { "full" } else { "quick" };
        match name {
            "epochs" => Some(data::Value::Integer(i64::from(self.budget_value(0)))),
            "generations" => None,
            "population" => Some(data::Value::Integer(i64::from(self.budget_value(2)))),
            "threads" => Some(data::Value::Integer(i64::from(self.budget_value(3)))),
            "tune_motor" if self.trainers[self.trainer].id == "navigation" => {
                Some(data::Value::Bool(self.motor))
            }
            _ => {
                let parameter = self.trainers[self.trainer]
                    .options
                    .iter()
                    .find(|option| option.id == name)?;
                self.options
                    .get(name)
                    .cloned()
                    .or_else(|| parameter.default_for(profile))
            }
        }
    }

    fn rule_condition_matches(&self, name: &str, condition: &data::RuleMatch) -> bool {
        let actual = self.effective_parameter_value(name);
        let present = actual.as_ref().is_some_and(data::Value::is_present);
        match condition {
            data::RuleMatch::Predicate {
                present: expected_present,
                not,
            } => {
                expected_present.is_none_or(|expected| present == expected)
                    && not
                        .as_ref()
                        .is_none_or(|excluded| actual.as_ref() != Some(excluded))
            }
            data::RuleMatch::Any(choices) => {
                actual.as_ref().is_some_and(|value| choices.contains(value))
            }
            data::RuleMatch::Exact(expected) => actual.as_ref() == Some(expected),
        }
    }

    fn validate_launch_rules(&self) -> Result<(), String> {
        let trainer = &self.trainers[self.trainer];
        for rule in &trainer.rules {
            if !rule
                .when
                .iter()
                .all(|(name, condition)| self.rule_condition_matches(name, condition))
            {
                continue;
            }
            let mut failed = false;
            for required in &rule.require {
                let present = if required == "generations" {
                    true
                } else {
                    self.effective_parameter_value(required)
                        .as_ref()
                        .is_some_and(data::Value::is_present)
                };
                failed |= !present;
            }
            for zero in &rule.require_zero {
                let is_zero = if zero == "generations" {
                    match self.budget[1] {
                        Some(value) => value == 0,
                        None => self
                            .budget_default()
                            .generations
                            .iter()
                            .all(|&value| value == 0),
                    }
                } else {
                    self.effective_parameter_value(zero)
                        .as_ref()
                        .is_none_or(data::Value::is_zero)
                };
                failed |= !is_zero;
            }
            if failed {
                return Err(rule
                    .message
                    .clone()
                    .unwrap_or_else(|| "Нарушена зависимость параметров эксперимента".into()));
            }
        }
        Ok(())
    }

    fn parameter_can_adjust(&self, index: usize) -> (bool, bool) {
        let Some(parameter) = self.trainers[self.trainer].options.get(index) else {
            return (false, false);
        };
        let profile = if self.full { "full" } else { "quick" };
        let optional = parameter.default_for(profile).is_none();
        let value = self.parameter_value(index);
        match parameter.kind.as_str() {
            "boolean" => (true, true),
            "choice" => {
                let current = value.as_ref().and_then(|value| match value {
                    data::Value::Text(text) => parameter.choices.iter().position(|v| v == text),
                    _ => None,
                });
                (
                    current.is_some_and(|index| index > 0 || optional),
                    !parameter.choices.is_empty()
                        && current.is_none_or(|index| index + 1 < parameter.choices.len()),
                )
            }
            "integer" | "number" => {
                let Some(value) = value.as_ref().and_then(data::Value::number) else {
                    return (false, parameter.min.is_some());
                };
                (
                    optional || parameter.min.is_none_or(|min| value > min),
                    parameter.max.is_none_or(|max| value < max),
                )
            }
            _ => (false, false),
        }
    }

    fn adjust_parameter(&mut self, index: usize, direction: i8) {
        let Some(parameter) = self.trainers[self.trainer].options.get(index) else {
            return;
        };
        let profile = if self.full { "full" } else { "quick" };
        let optional = parameter.default_for(profile).is_none();
        let current = self.parameter_value(index);
        let next = match parameter.kind.as_str() {
            "integer" | "number" => {
                let Some(min) = parameter.min else { return };
                let max = parameter.max.unwrap_or(f64::INFINITY);
                let value = match current.as_ref().and_then(data::Value::number) {
                    Some(value) if optional && direction < 0 && value <= min => {
                        let id = parameter.id.clone();
                        self.options.remove(&id);
                        return;
                    }
                    Some(value) => (value + parameter.step.unwrap_or(1.) * f64::from(direction))
                        .clamp(min, max),
                    None if direction >= 0 => min,
                    None => return,
                };
                if parameter.kind == "integer" {
                    data::Value::Integer(value.round() as i64)
                } else {
                    data::Value::Number(value)
                }
            }
            "boolean" => {
                let current = current.is_some_and(|value| value == data::Value::Bool(true));
                data::Value::Bool(!current)
            }
            "choice" => {
                if parameter.choices.is_empty() {
                    return;
                }
                let current = current.as_ref().and_then(|value| match value {
                    data::Value::Text(text) => parameter.choices.iter().position(|v| v == text),
                    _ => None,
                });
                let next = match current {
                    Some(0) if optional && direction < 0 => {
                        let id = parameter.id.clone();
                        self.options.remove(&id);
                        return;
                    }
                    Some(index) => (index as i32 + i32::from(direction))
                        .clamp(0, parameter.choices.len() as i32 - 1) as usize,
                    None if direction >= 0 => 0,
                    None => return,
                };
                data::Value::Text(parameter.choices[next].clone())
            }
            _ => return,
        };
        self.options.insert(parameter.id.clone(), next);
    }

    fn action(&mut self, action: Action) -> Result<(), String> {
        let starting = matches!(action, Action::Start | Action::LoopLab);
        if !matches!(action, Action::EditNumber(field)
            if self.number_edit.as_ref().is_some_and(|edit| edit.field == field))
            && !self.finish_number(starting)
            && starting
        {
            return Err(self.number_error.as_ref().unwrap().1.clone());
        }
        match action {
            Action::Close => {}
            Action::SpatialOpen(artifact) => self.open_spatial(artifact)?,
            Action::MotionVersion(side, delta) => {
                if self.spatial.running {
                    return Ok(());
                }
                if let Some(index) = self.adjacent_motion_version(side, delta) {
                    let mut versions = self.spatial_versions;
                    versions[side] = Some(index);
                    let reference = if side == 0 { self.spatial.input(1).cloned() } else { None };
                    self.show_spatial(versions, false, reference)?;
                }
            }
            Action::BattleOpen(artifact) => {
                self.pending_battle = Some(
                    self.battle_checkpoint(artifact)
                        .ok_or("Файл весов боевого ИИ недоступен")?,
                );
            }
            Action::BattleWatch(league) => {
                self.auto_watch = false;
                self.awaiting_broadcast = false;
                self.cancel_replay_load();
                let index = self
                    .battle_samples(league)
                    .next()
                    .ok_or("Тренер ещё не записал бой")?;
                self.choose_battle_sample(index, true)?;
            }
            Action::BattleLive => {
                if self.awaiting_broadcast {
                    self.awaiting_broadcast = false;
                    return Ok(());
                }
                if self.contact_broadcast() && self.auto_watch {
                    self.auto_watch = false;
                    self.pending_replay = None;
                    self.cancel_replay_load();
                    return Ok(());
                }
                let sample = self.live_entry();
                if sample.is_none() {
                    if self.contact_can_queue() {
                        self.auto_watch = true;
                        self.bad_first_attempts.clear();
                        return Ok(());
                    }
                    if self.can_await_broadcast() {
                        self.awaiting_broadcast = true;
                        self.auto_watch = false;
                        self.bad_first_attempts.clear();
                        return Ok(());
                    }
                }
                let sample = sample.ok_or("Сейчас нет трансляции")?;
                self.auto_watch = false;
                self.cancel_replay_load();
                self.pending_replay = Some(ReplaySource::Battle(sample));
            }
            Action::Recordings => {
                self.awaiting_broadcast = false;
                if self.auto_watch {
                    self.auto_watch = false;
                    self.pending_replay = None;
                    self.cancel_replay_load();
                }
                self.details_open = true;
                self.select_tab(Tab::Attempts);
            }
            Action::BattleSample(index) | Action::PlayPlotRecording(_, _, index) => {
                self.auto_watch = false;
                self.awaiting_broadcast = false;
                self.cancel_replay_load();
                self.choose_battle_sample(index, false)?;
                if let Action::PlayPlotRecording(stage, step, _) = action {
                    self.stage = Some(stage);
                    self.chart_step = Some(step);
                }
            }
            Action::SpatialFollow(follow) => {
                self.set_motion_follow(follow && self.can_follow_motion());
                if self.spatial_follow && self.spatial.ready()
                    && !self.spatial.playing && !self.spatial.completed
                {
                    self.spatial
                        .control(spatial::Control::Play, self.repo.as_deref());
                }
            }
            Action::Spatial(control) => self.spatial.control(control, self.repo.as_deref()),
            Action::Trainer(i) => {
                if self.trainer != i {
                    self.reset_parameters();
                }
                self.trainer = i;
            }
            Action::Reinforcement(enabled) => {
                match self.trainers[self.trainer].id.as_str() {
                    "walking" => self.walking_reinforcement = enabled,
                    "battle" => self.battle_reinforcement = enabled,
                    _ => return Ok(()),
                }
                self.launch_parameters = false;
            }
            Action::Full(full) => {
                if self.full != full && !self.reinforcement() {
                    self.reset_parameters();
                }
                self.full = full;
            }
            Action::Motor(motor) => self.motor = motor,
            Action::Settings(show) => {
                self.settings = show;
                self.launch_parameters = false;
                if show {
                    self.history_open = false;
                    self.campaigns_open = false;
                }
            }
            Action::LaunchParameters(show) => self.launch_parameters = show,
            Action::History(show) => {
                self.history_open = show;
                self.campaigns_open = false;
                if show {
                    self.settings = false;
                }
                self.last_campaign_scan = None;
            }
            Action::Details(show) => self.details_open = show,
            Action::UseLoopLab(enabled) => self.use_looplab = enabled,
            Action::RunFilter(filter) => self.run_filter = filter,
            Action::EditNumber(field) => self.begin_number_edit(field),
            Action::Option(index, direction) => self.adjust_parameter(index, direction),
            Action::ResetBudget => {
                self.reset_parameters();
                self.motor = false;
            }
            Action::Start => self.start()?,
            Action::LoopLab => self.start_looplab()?,
            Action::LoopLabOpen => {
                let url = self.looplab_url.clone().ok_or("Loop Lab ещё не запущен")?;
                self.open_in_background(move || open_url(&url))?;
            }
            Action::Campaigns(show) => {
                self.cancel_replay_load();
                self.campaigns_open = show;
                if show {
                    self.auto_watch = false;
                }
                self.notice.clear();
                self.last_poll = None;
                self.last_campaign_scan = None;
            }
            Action::CampaignPage(delta) => {
                self.campaign_page = self
                    .campaign_page
                    .saturating_add_signed(delta as isize)
                    .min(self.campaigns.len().saturating_sub(1) / view::CAMPAIGN_PAGE);
            }
            Action::CampaignSelect(index) => {
                if let Some(item) = self
                    .campaigns
                    .get(index)
                    .filter(|item| self.watch_campaign.as_ref() != Some(&item.id))
                {
                    self.campaign_id = Some(item.id.clone());
                    self.watch_campaign = self.campaign_id.clone();
                    self.watch_node = None;
                    self.auto_watch = false;
                    if self.tab == Tab::Campaign {
                        self.select_tab(Tab::Curves);
                    }
                    self.details_open = false;
                    self.reset_view(PathBuf::new());
                    self.campaign_replay_page = 0;
                    self.cancel_replay_load();
                    self.notice.clear();
                    self.campaign_details = None;
                    self.campaign_history = None;
                    self.last_campaign_scan = None;
                    self.last_poll = None;
                }
            }
            Action::CampaignFolder => {
                let campaign = self.selected_campaign().ok_or("Кампания не выбрана")?;
                let path = campaign.path.clone();
                self.open_in_background(move || open(&path))?;
            }
            Action::CampaignOpen => {
                let campaign = self.selected_campaign().ok_or("Кампания не выбрана")?;
                let url = self
                    .campaign_url(&campaign.id)
                    .ok_or("Укажите LOOPLAB_HARNESS_URL")?;
                self.open_in_background(move || open_url(&url))?;
            }
            Action::CampaignReplayPage(delta) => {
                if let Some(details) = self.visible_replay_page() {
                    let page = details.replay_page;
                    let next = match delta {
                        -1 if page > 0 => page - 1,
                        1 if details.more_replays => page + 1,
                        _ => return Ok(()),
                    };
                    self.campaign_replay_page = next;
                    self.cancel_replay_load();
                    self.notice.clear();
                    self.last_campaign_scan = None;
                    self.last_poll = None;
                }
            }
            Action::CampaignReplay(index) => {
                if self.replay_load.is_some() {
                    return Ok(());
                }
                let recording = self
                    .visible_replay_page()
                    .and_then(|details| {
                        details
                            .replays
                            .get(index + details.replay_page * campaign::REPLAYS_PER_PAGE)
                    })
                    .cloned()
                    .ok_or("Запись боя больше не доступна")?;
                self.auto_watch = false;
                self.pending_replay = Some(ReplaySource::Campaign(recording, false));
            }
            Action::ConfirmStop(show) => {
                self.confirm_stop = if show { self.stop_target() } else { None };
            }
            Action::Stop => self.stop_confirmed()?,
            Action::Browse(i) => {
                self.auto_watch = false;
                self.watch_campaign = None;
                self.watch_node = None;
                if self.tab == Tab::Campaign {
                    self.select_tab(Tab::Curves);
                }
                if let Some(entry) = self.history.get(i) {
                    let profile = entry.manifest.profile.as_str();
                    let tab = match profile {
                        TACTIC_PROBE_PROFILE => Some(Tab::Attempts),
                        REFLECTION_CHECK_PROFILE => Some(Tab::Curves),
                        _ => None,
                    };
                    self.browse(entry.path.clone());
                    self.details_open = true;
                    if let Some(tab) = tab {
                        self.select_tab(tab);
                    }
                }
            }
            Action::HistoryPage(delta) => {
                self.history_page = self
                    .history_page
                    .saturating_add_signed(delta as isize)
                    .min(self.local_runs().count().saturating_sub(1) / view::HISTORY_PAGE)
            }
            Action::Pin => {
                if self
                    .pinned
                    .as_ref()
                    .is_some_and(|pin| pin.path == self.selected.path)
                {
                    self.pinned = None;
                } else if !self.selected.path.as_os_str().is_empty() {
                    self.pin(self.selected.path.clone());
                }
            }
            Action::ComparePicker(show) => {
                self.comparison.picker = show;
                self.comparison.source = None;
            }
            Action::CompareChoose(index) => {
                if let Some(entry) = self.history.get(index) {
                    if entry.path != self.selected.path
                        && self.trainer_for(&self.selected) == Some(entry.manifest.trainer.as_str())
                    {
                        self.pin(entry.path.clone());
                        self.comparison.picker = false;
                        self.comparison.source = None;
                    }
                }
            }
            Action::CompareSwap => {
                if let Some(pinned) = self
                    .pinned
                    .as_mut()
                    .filter(|pinned| pinned.path != self.selected.path)
                {
                    let page = self.page;
                    std::mem::swap(&mut self.selected, pinned);
                    self.reset_selection();
                    self.page = page;
                    self.comparison.source = None;
                    self.last_poll = None;
                }
            }
            Action::CompareSplit(index) => {
                if let Some(cases) = self.paired_cases() {
                    self.comparison.scope = index
                        .and_then(|i| {
                            comparison::splits(&cases)
                                .get(i)
                                .map(|split| comparison::Scope::Split((*split).to_owned()))
                        })
                        .unwrap_or(comparison::Scope::All);
                    self.comparison.detail = None;
                    self.comparison.source = None;
                    self.page = 0;
                }
            }
            Action::CompareMetric(metric) => {
                self.comparison.metric = metric;
                self.page = 0;
            }
            Action::CompareIncomplete(only) => {
                self.comparison.incomplete_only = only;
                self.comparison.detail = None;
                self.comparison.source = None;
                self.page = 0;
            }
            Action::CompareCase(index) => {
                if let Some(cases) = self.paired_cases() {
                    let splits = comparison::splits(&cases);
                    let scope = self.comparison.scope.selected(&splits);
                    if let Some((key, ..)) = comparison::rows(
                        &cases,
                        scope,
                        self.comparison.metric,
                        self.comparison.incomplete_only,
                    )
                    .get(index)
                    {
                        self.comparison.detail =
                            (self.comparison.detail.as_ref() != Some(*key)).then(|| (*key).clone());
                        self.comparison.source = None;
                    }
                }
            }
            Action::CompareVerifiedMatch(step, index) => {
                if let Some(record) = self.selected.generations
                    .get(&("verify".into(), step))
                    .and_then(|generation| generation.matches.get(index))
                {
                    self.comparison.detail = Some(comparison::CaseKey::from(record));
                    self.comparison.focus_side = Some(record.side.clone());
                    self.comparison.picker = false;
                    self.comparison.source = None;
                    self.select_tab(Tab::Comparison);
                }
            }
            Action::CompareAllCases => {
                self.comparison.focus_side = None;
                self.comparison.detail = None;
                self.comparison.source = None;
                self.page = 0;
            }
            Action::CompareMatch(index, column) => {
                if let Some(cases) = self.paired_cases() {
                    if let Some((side, pair)) = self
                        .comparison
                        .detail
                        .as_ref()
                        .and_then(|key| cases.get(key))
                        .and_then(|case| case.sides.iter().nth(index))
                    {
                        if pair
                            .get(column)
                            .is_some_and(|observation| observation.source().is_some())
                        {
                            self.comparison.source = Some(comparison::Source {
                                side: side.clone(),
                                column,
                            });
                        }
                    }
                }
            }
            Action::CloseCompareMatch => self.comparison.source = None,
            Action::Tab(tab) => {
                if tab == Tab::Campaign {
                    if !self.watching_selected_campaign() {
                        return Ok(());
                    }
                    self.details_open = true;
                }
                self.select_tab(tab);
            }
            Action::Course(course) => {
                self.course = Some(course);
                self.course_point = None;
            }
            Action::CourseRecordings(course) => {
                self.course_recordings_only = course.is_some();
                if let Some(course) = course {
                    if self.course != Some(course) {
                        self.course = Some(course);
                        self.course_point = None;
                    }
                }
            }
            Action::CoursePoint(step) => self.course_point = step,
            Action::Stage(i) => {
                self.stage = Some(i);
                self.metric = None;
                self.chart_step = None;
            }
            Action::Metric(i) => {
                if let Some(stage) = view::plot_stage(self) {
                    self.stage = Some(stage);
                    self.metric = view::metric_names(&self.selected.stages[stage])
                        .get(i)
                        .map(|name| (*name).clone());
                }
            }
            Action::FollowPlot => self.chart_step = None,
            Action::PlotPoint(stage, step) => {
                self.stage = Some(stage);
                self.chart_step = Some(step);
            }
            Action::StepPlot(direction) => {
                if let Some((stage, step)) = view::adjacent_plot_step(self, direction) {
                    self.stage = Some(stage);
                    self.chart_step = Some(step);
                }
            }
            Action::InspectGeneration(tab, stage, step) => {
                if let Some(stage) = self.selected.stages.get(stage) {
                    let key = (stage.id.clone(), step);
                    if self.selected.generations.contains_key(&key) {
                        self.select_tab(tab);
                        self.generation = Some(key);
                    }
                }
            }
            Action::ShowChart => {
                if let Some((key, _)) = view::generation(self) {
                    let step = key.1;
                    self.stage = self
                        .selected
                        .stages
                        .iter()
                        .position(|stage| stage.id == key.0 && !stage.series.is_empty());
                    self.chart_step = self.stage.map(|_| step);
                    self.metric = self.stage.and_then(|index| {
                        let stage = &self.selected.stages[index];
                        let has_step = |name: &str| {
                            stage
                                .series
                                .get(name)
                                .is_some_and(|points| points.iter().any(|point| point.0 == step))
                        };
                        self.metric
                            .as_deref()
                            .filter(|name| has_step(name))
                            .map(str::to_owned)
                            .or_else(|| {
                                view::metric_names(stage)
                                    .into_iter()
                                    .find(|name| has_step(name))
                                    .cloned()
                            })
                    });
                }
                self.select_tab(Tab::Curves);
            }
            Action::Generation(i) => {
                self.generation = view::generation_keys(self).get(i).map(|key| (*key).clone());
                self.page = 0;
                self.candidate = None;
                self.opponent = None;
                self.match_detail = None;
            }
            Action::Latest => {
                self.stage = None;
                self.metric = None;
                self.chart_step = None;
                self.generation = None;
                self.page = 0;
                self.candidate = None;
                self.opponent = None;
                self.match_detail = None;
            }
            Action::Page(page) => {
                self.pin_table_generation();
                if self.tab == Tab::Comparison
                    && (self.comparison.picker || self.comparison_reference().is_none())
                {
                    self.comparison.picker_page = page;
                } else {
                    self.page = page;
                    if self.tab == Tab::Comparison {
                        self.comparison.detail = None;
                        self.comparison.source = None;
                    }
                }
                self.match_detail = None;
            }
            Action::Candidate(i) => {
                let selection = view::generation(self).and_then(|(key, generation)| {
                    generation
                        .candidates
                        .get(i)
                        .map(|c| (key.clone(), c.id.clone()))
                });
                if let Some((key, id)) = selection {
                    self.candidate_page = self.page;
                    self.select_tab(Tab::Matches);
                    self.generation = Some(key);
                    self.candidate = Some(id);
                }
            }
            Action::CandidateRecordings(i) => {
                self.pin_table_generation();
                if let Some(candidate) = view::generation(self)
                    .and_then(|(_, generation)| generation.candidates.get(i))
                {
                    self.candidate = (self.candidate.as_deref() != Some(candidate.id.as_str()))
                        .then(|| candidate.id.clone());
                    self.candidate_recording_page = 0;
                }
            }
            Action::CandidateRecordingPage(page) => self.candidate_recording_page = page,
            Action::BackToCandidates => {
                self.select_tab(Tab::Population);
                self.page = self.candidate_page;
            }
            Action::AllMatches => self.select_tab(Tab::Matches),
            Action::Opponent(index) => {
                if index.is_some() {
                    self.pin_table_generation();
                }
                self.opponent = index.and_then(|i| {
                    view::generation(self).and_then(|(_, generation)| {
                        view::opponent_results(generation, self.candidate.as_deref())
                            .keys()
                            .nth(i)
                            .map(|name| (*name).to_owned())
                    })
                });
                self.page = 0;
                self.match_detail = None;
            }
            Action::MatchDetail(i) => {
                self.pin_table_generation();
                self.match_detail = (self.match_detail != Some(i)).then_some(i);
            }
            Action::Open(i) => {
                if let Some((path, ..)) = self.selected.artifacts.get(i) {
                    self.open_file(path.clone())?;
                }
            }
            Action::Folder => {
                let path = self.selected.path.clone();
                self.open_in_background(move || open(&path))?;
            }
            Action::Log => self.open_file(PathBuf::from("trainer.log"))?,
        }
        Ok(())
    }

    fn open_file(&mut self, file: PathBuf) -> Result<(), String> {
        let path = self.selected.path.clone();
        self.open_in_background(move || open_run_file(&path, &file))
    }

    fn open_in_background(
        &mut self,
        open: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new().name("ml-lab-open".into()).spawn(move || {
            let _ = sender.send(open());
        }).map_err(|error| error.to_string())?;
        *self.open_result.get_mut().unwrap() = Some(receiver);
        Ok(())
    }

    fn browse(&mut self, path: PathBuf) {
        if self.selected.path != path {
            self.reset_view(path);
            if self.manifest_for(&self.selected).is_some_and(|manifest| {
                matches!(manifest.profile.as_str(), OPENING_CHECK_PROFILE | CONTACT_CHECK_PROFILE)
            }) {
                self.select_tab(Tab::Unseen);
            }
        }
        self.settings = false;
        self.notice.clear();
    }

    fn pin(&mut self, path: PathBuf) {
        if self.pinned.as_ref().is_none_or(|run| run.path != path) {
            self.pinned = Some(Run { path, ..default() });
            self.last_poll = None;
        }
    }

    fn local_runs(&self) -> impl Iterator<Item = (usize, &Entry)> {
        self.history.iter().enumerate().filter(|(_, entry)| {
            self.external_root
                .as_ref()
                .is_none_or(|root| !entry.path.starts_with(root))
        })
    }

    fn manifest_for<'a>(&'a self, run: &'a Run) -> Option<&'a data::Manifest> {
        run.manifest.as_ref().or_else(|| {
            self.history
                .iter()
                .find(|entry| entry.path == run.path)
                .map(|entry| &entry.manifest)
        })
    }

    fn trainer_for<'a>(&'a self, run: &'a Run) -> Option<&'a str> {
        self.manifest_for(run)
            .map(|manifest| manifest.trainer.as_str())
            .or_else(|| {
                self.child
                    .as_ref()
                    .filter(|child| child.path == run.path)
                    .map(|child| child.trainer.as_str())
            })
    }

    fn comparison_reference(&self) -> Option<&Run> {
        let b = self
            .pinned
            .as_ref()
            .filter(|b| b.path != self.selected.path)?;
        let trainer = self.trainer_for(&self.selected)?;
        (self.trainer_for(b) == Some(trainer)).then_some(b)
    }

    fn paired_cases(&self) -> Option<comparison::Cases> {
        let b = self.comparison_reference()?;
        let trainer = self.trainer_for(&self.selected)?;
        Some(comparison::cases(&self.selected, b, trainer))
    }

    fn live_battle_run(&self) -> bool {
        if self.selected.status.is_some() || self.trainer_for(&self.selected) != Some("battle") {
            return false;
        }
        self.selected.activity == data::Activity::Recent
            || self
                .child
                .as_ref()
                .is_some_and(|child| child.path == self.selected.path)
    }

    fn watch_interval(&self) -> i64 {
        match self.effective_parameter_value("watch_every") {
            Some(data::Value::Integer(value)) => value,
            _ => 10,
        }
    }

    fn runs_visible(&self) -> bool {
        self.history_open || self.campaigns_open
    }

    fn details_visible(&self) -> bool {
        self.details_open || self.fixture && !self.runs_visible() && self.tab != Tab::Curves
    }

    fn campaign_visible(&self) -> bool {
        self.selected_campaign().is_some()
            && (self.runs_visible() && self.run_filter != RunFilter::Local
                || self.details_visible() && self.tab == Tab::Campaign && self.watching_selected_campaign())
    }

    fn summary_signature(&self) -> RunCardState {
        RunCardState {
            path: self.selected.path.clone(),
            has_manifest: self.manifest_for(&self.selected).is_some(),
            watched_campaign: self.watching_selected_campaign(),
            activity: self.selected.activity,
            caught_up: self.selected.caught_up,
            terminal: self.selected.status.as_ref().map(|(status, _)| status.clone()),
            attempt: self.watch_node,
            active_attempt: match self.stop_target() {
                Some(StopTarget::LoopLab { attempt, .. }) => Some(attempt),
                _ => None,
            },
            stopped: self.watched_attempt_stopped(),
            notice: self.notice.clone(),
        }
    }

    fn reinforcement(&self) -> bool {
        match self.trainers[self.trainer].id.as_str() {
            "walking" => self.walking_reinforcement,
            "battle" => self.battle_reinforcement,
            _ => false,
        }
    }

    fn open_first_attempt(&mut self) -> Result<bool, String> {
        if !(self.auto_watch || self.awaiting_broadcast)
            || self.looplab.is_some()
            || self.replay_load.is_some()
            || self.pending_replay.is_some()
        {
            return Ok(false);
        }
        if self.awaiting_broadcast {
            if self.selected.caught_up && !self.stage_broadcasts() {
                self.awaiting_broadcast = false;
                return Ok(true);
            }
            if let Some(sample) = self.live_entry() {
                self.awaiting_broadcast = false;
                self.pending_replay = Some(ReplaySource::Battle(sample));
                return Ok(true);
            }
            return Ok(false);
        }
        if let Some(sample) = self.current_live_sample() {
            self.pending_replay = Some(ReplaySource::Battle(sample));
            return Ok(true);
        }
        if self.contact_broadcast() {
            if let Some(sample) = self.live_entry() {
                self.pending_replay = Some(ReplaySource::Battle(sample));
                return Ok(true);
            }
            if !self.contact_can_queue() && self.selected.caught_up {
                self.auto_watch = false;
                return Ok(true);
            }
            return Ok(false);
        }
        let effective_watch_every = self
            .manifest_for(&self.selected)
            .and_then(|manifest| manifest.parameters.watch_every)
            .unwrap_or_else(|| self.watch_interval());
        let sample_index = self
            .battle_samples(false)
            .find(|&index| {
                let artifact = &self.selected.artifacts[index];
                is_attempt_kind(&artifact.4) && !self.bad_first_attempts.contains(&artifact.0)
            })
            .or_else(|| {
                (effective_watch_every == 0 || self.selected.status.is_some())
                    .then(|| self.battle_samples(false)
                        .find(|&index| !self.bad_first_attempts.contains(&self.selected.artifacts[index].0)))
                    .flatten()
            });
        if let Some(index) = sample_index {
            self.choose_battle_sample(index, true)?;
            return Ok(true);
        }
        let archive_ready = self.selected.path.as_os_str().is_empty() || self.selected.caught_up;
        if archive_ready {
            let latest = self.watch_node.or_else(|| self.watched_campaign_details()?.latest_attempt);
            if let Some(recording) = self.campaign_check(latest, &self.bad_first_checks) {
                self.pending_replay = Some(ReplaySource::Campaign(recording, true));
                return Ok(true);
            }
        }
        if matches!(
            self.trainer_for(&self.selected),
            Some("walking" | "navigation")
        ) && (effective_watch_every == 0
            || self.selected.status.is_some() && self.selected.caught_up)
            && self.motion_checkpoint(&self.selected, None).is_some()
        {
            self.open_spatial(None)?;
            self.auto_watch = false;
            return Ok(true);
        }
        if archive_ready && self.watched_campaign_details().is_some_and(|details| details.finished) {
            self.notice = "Кампания завершена".into();
            self.auto_watch = false;
            return Ok(true);
        }
        if self.watch_campaign.is_none()
            && self.selected.status.is_some()
            && self.selected.caught_up
        {
            self.auto_watch = false;
            return Ok(true);
        }
        Ok(false)
    }

    fn live_motion_run(&self) -> bool {
        if self.selected.status.is_some()
            || !matches!(
                self.trainer_for(&self.selected),
                Some("walking" | "navigation")
            )
        {
            return false;
        }
        self.selected.activity == data::Activity::Recent
            || self
                .child
                .as_ref()
                .is_some_and(|child| child.path == self.selected.path)
    }

    fn set_motion_follow(&mut self, follow: bool) {
        self.spatial_follow = follow;
        self.spatial.autoplay = follow;
    }

    fn reset_motion_selection(&mut self) {
        self.set_motion_follow(false);
        self.spatial_versions = [None; 2];
    }

    fn can_follow_motion(&self) -> bool {
        self.live_motion_run() || self.adjacent_motion_version(0, 1).is_some()
    }

    fn refresh_spatial(&mut self) -> bool {
        if !self.spatial_follow || !self.spatial.open || self.spatial.running
            || (self.spatial.ready() && !self.spatial.completed)
        {
            return false;
        }
        if let Some(next) = self.adjacent_motion_version(0, 1) {
            if !self.spatial.completed {
                return false;
            }
            let reference = self.spatial.input(1).cloned();
            let versions = [Some(next), self.spatial_versions[1]];
            if let Err(error) = self.show_spatial(versions, true, reference) {
                self.spatial.message = error;
            }
            return true;
        }
        if self.selected.caught_up && self.selected.status.is_some() {
            self.set_motion_follow(false);
            return true;
        }
        false
    }

    fn battle_follow_step(
        &self,
        follow: BattleFollow,
    ) -> (Option<BattleFollow>, Option<BattleRequest>) {
        if follow.run != self.selected.path {
            return (None, None);
        }
        if let Some(request) = self
            .battle_checkpoint(None)
            .filter(|request| request.weights != follow.loaded)
        {
            return (None, Some(request));
        }
        (
            self.live_battle_run().then_some(follow),
            None,
        )
    }

    fn battle_checkpoint(&self, index: Option<usize>) -> Option<BattleRequest> {
        let run = &self.selected;
        let manifest = self.manifest_for(run)?;
        if manifest.trainer != "battle" {
            return None;
        }
        let checkpoint =
            |artifact: &&(PathBuf, String, String, u32, String)| artifact.4 == "checkpoint";
        let artifact = if let Some(index) = index {
            run.artifacts.get(index).filter(checkpoint)?
        } else {
            run.artifacts
                .iter()
                .rev()
                .filter(checkpoint)
                .find(|artifact| artifact.0 == Path::new("model.ron"))
                .or_else(|| run.artifacts.iter().rev().find(checkpoint))?
        };
        let weights = run.checkpoints.get(&artifact.0)?.clone();
        let follow = index.is_none() && self.live_battle_run();
        Some(BattleRequest {
            run: run.path.clone(),
            weights,
            label: format!(
                "{} · {}",
                view::manifest_stamp(&run.path, manifest),
                artifact.0.display()
            ),
            follow,
        })
    }

    fn motion_index(&self, run: &Run) -> Option<usize> {
        let checkpoints = run.artifacts.iter().enumerate().rev().filter(|(_, artifact)| artifact.4 == "checkpoint");
        checkpoints.clone().find(|(_, artifact)| artifact.0 == Path::new("model.ron"))
            .or_else(|| checkpoints.into_iter().next()).map(|(index, _)| index)
    }

    fn motion_checkpoint(&self, run: &Run, index: Option<usize>) -> Option<spatial::Input> {
        let manifest = self.manifest_for(run)?;
        let model = match manifest.trainer.as_str() {
            "walking" => "Шаги",
            "navigation" => "Навигация",
            _ => return None,
        };
        let artifact = run.artifacts.get(index.or_else(|| self.motion_index(run))?)?;
        if artifact.4 != "checkpoint" {
            return None;
        }
        let weights = run.checkpoints.get(&artifact.0)?.clone();
        Some(spatial::Input {
            weights: Some(weights),
            label: format!("{model} · {} · {}", artifact.1, artifact.0.display()),
        })
    }

    fn first_motion_version(&self, skip: Option<usize>) -> Option<usize> {
        (0..self.selected.artifacts.len()).find(|&index| {
            Some(index) != skip && self.motion_checkpoint(&self.selected, Some(index)).is_some()
        })
    }

    fn early_motion_reference(&self, skip: Option<usize>) -> Option<usize> {
        if self.pinned.as_ref().and_then(|run| self.motion_checkpoint(run, None)).is_some() {
            None
        } else {
            self.first_motion_version(skip)
        }
    }

    fn adjacent_motion_version(&self, side: usize, delta: i8) -> Option<usize> {
        let current = *self.spatial_versions.get(side)?;
        let exists = |index| self.motion_checkpoint(&self.selected, Some(index)).is_some();
        if delta < 0 {
            (0..current?).rev().find(|&index| exists(index))
        } else {
            (current.map_or(0, |index| index + 1)..self.selected.artifacts.len())
                .find(|&index| exists(index))
        }
    }

    fn open_spatial(&mut self, artifact: Option<usize>) -> Result<(), String> {
        if self.spatial.running {
            return Ok(());
        }
        let follow = artifact.is_none() && self.live_motion_run();
        let index = artifact.or_else(|| {
            if follow {
                self.first_motion_version(None).or_else(|| self.motion_index(&self.selected))
            } else {
                self.motion_index(&self.selected)
            }
        });
        let baseline = self.early_motion_reference(if follow { None } else { index });
        self.show_spatial([index, baseline], follow, None)
    }

    fn show_spatial(
        &mut self,
        versions: [Option<usize>; 2],
        follow: bool,
        reference: Option<spatial::Input>,
    ) -> Result<(), String> {
        let checkpoint = |index: Option<usize>| {
            index.map(|index| self.motion_checkpoint(&self.selected, Some(index))
                .ok_or("Файл весов для ходовой недоступен")).transpose()
        };
        let a = checkpoint(versions[0])?.unwrap_or_else(|| spatial::Input {
            weights: self
                .repo
                .as_ref()
                .map(|repo| repo.join("data/walking-ml.ron")),
            label: "Гибрид · пакеты игры".into(),
        });
        let b = match reference {
            Some(input) => input,
            None => checkpoint(versions[1])?
                .or_else(|| self.pinned.as_ref().and_then(|run| self.motion_checkpoint(run, None)))
                .unwrap_or_else(|| spatial::Input {
                    weights: None,
                    label: "Классический контроллер".into(),
                }),
        };
        self.set_motion_follow(follow);
        self.spatial_versions = versions;
        self.spatial.open(self.repo.as_deref(), [a, b]);
        Ok(())
    }
}

fn launch_local_trainer(
    root: PathBuf,
    repo: PathBuf,
    args: Vec<OsString>,
    command: impl FnOnce(&Path) -> Command,
) -> Result<Child, String> {
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let mut command = command(&repo);
    command
        .current_dir(&repo)
        .arg(repo.join("scripts/ml-lab.py"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hidden(&mut command).spawn().map_err(|error| {
        format!("Python не запустился: {error}. Проверьте .venv-ml или RTS_ML_PYTHON.")
    })
}

fn monitor_local_trainer(
    mut child: Child,
    path: &Path,
    stop_requests: Receiver<()>,
    updates: &mpsc::Sender<LocalTrainerUpdate>,
) -> Result<ExitStatus, String> {
    const POLL_INTERVAL: Duration = Duration::from_millis(100);
    let mut stop_pending = false;
    let mut wait_failed = false;
    loop {
        match child.try_wait() {
            Ok(Some(exit)) => return Ok(exit),
            Ok(None) => wait_failed = false,
            Err(error) if !wait_failed => {
                let _ = updates.send(LocalTrainerUpdate::WaitFailed(error));
                wait_failed = true;
            }
            Err(_) => {}
        }
        if stop_pending {
            match request_stop(path) {
                Ok(false) => {
                    // The launcher creates the run directory itself. A stop
                    // requested during startup is retried once it exists.
                    std::thread::sleep(POLL_INTERVAL);
                    continue;
                }
                Ok(true) => {}
                Err(error) => {
                    let _ = updates.send(LocalTrainerUpdate::StopFailed(error));
                }
            }
            stop_pending = false;
        }
        match stop_requests.recv_timeout(POLL_INTERVAL) {
            Ok(()) => stop_pending = true,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return child.wait().map_err(|error| error.to_string());
            }
        }
    }
}

fn request_stop(path: &Path) -> std::io::Result<bool> {
    match fs::write(path.join("stop.request"), b"stop\n") {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn apply(run: &mut Run, delta: Delta, with_log: bool) -> bool {
    if run.path != delta.path || run.cursor != delta.start {
        return false;
    }
    // The watch and its live text read telemetry in place once the battle is open.
    let telemetry_only = !delta.events.is_empty() && delta.events.iter().all(|event| {
        matches!(event, data::Event::WalkingTrial { .. } | data::Event::BattleTrial { .. })
            || matches!(event, data::Event::LiveAttempt { stage, ordinal, .. }
                if data::walking_live_stage(stage) || run.live_attempts.get(ordinal).is_some_and(|attempt| attempt.stage == *stage))
    });
    let changed = delta.restarted
        || run.cursor != delta.cursor && !telemetry_only
        || run.caught_up != delta.caught_up
        || run.activity != delta.activity
        || delta
            .manifest
            .as_ref()
            .is_some_and(|m| run.manifest.as_ref() != Some(m))
        || delta
            .error
            .as_ref()
            .is_some_and(|e| run.error.as_ref() != Some(e))
        || (with_log && delta.log.as_ref().is_some_and(|log| *log != run.log));
    if delta.restarted {
        *run = Run {
            path: delta.path,
            ..default()
        };
    }
    if let Some(manifest) = delta.manifest {
        run.manifest = Some(manifest);
    }
    run.checkpoints.extend(delta.checkpoints);
    if let Some(floor) = delta.attempt_floor {
        run.attempt_floor = Some(floor);
    }
    run.cursor = delta.cursor;
    run.caught_up = delta.caught_up;
    run.activity = delta.activity;
    if delta.error.is_some() {
        run.error = delta.error;
    }
    if with_log {
        if let Some(log) = delta.log {
            run.log = log;
        }
    }
    for event in delta.events {
        run.add(event);
    }
    changed
}

fn hidden(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
}

fn invoke_looplab(
    repo: &Path,
    connection: LoopLabConnection,
    operation: LoopLabCommand,
    args: &[OsString],
) -> Result<LoopLabReply, String> {
    let (name, cli, report_flag) = match operation {
        LoopLabCommand::Start => ("launch", "start", "--launch-report"),
        LoopLabCommand::Stop => ("stop", "stop", "--stop-report"),
    };
    let directory = repo.join("out/looplab");
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let report = directory.join(format!("{name}-{}-{stamp}.json", std::process::id()));
    let python = std::env::var_os("RTS_LOOPLAB_PYTHON").unwrap_or_else(|| {
        let candidates = if cfg!(windows) {
            ["out/looplab-venv/Scripts/python.exe", ".venv-ml/Scripts/python.exe"]
        } else {
            ["out/looplab-venv/bin/python", ".venv-ml/bin/python"]
        };
        candidates.into_iter()
            .map(|rel| repo.join(rel))
            .find(|candidate| candidate.is_file())
            .map(PathBuf::into_os_string)
            .unwrap_or_else(|| OsString::from(if cfg!(windows) { "python" } else { "python3" }))
    });
    let log = fs::File::create(report.with_extension("log")).map_err(|e| e.to_string())?;
    let mut command = Command::new(python);
    if let Some(url) = connection.url {
        command.env("LOOPLAB_HARNESS_URL", url);
    }
    if std::env::var_os("RTS_ML_PYTHON").is_none() {
        if let Some(python) = connection.training_python {
            command.env("RTS_ML_PYTHON", python);
        }
    }
    command.current_dir(repo)
        .arg(repo.join("scripts/ml_lab_looplab.py"))
        .arg(cli)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    if let Some(root) = connection.run_root {
        command.arg("--run-root").arg(root);
    }
    command.args(args).arg(report_flag).arg(&report);
    let status = hidden(&mut command).status().map_err(|e| e.to_string())?;
    let report = fs::read(&report).map_err(|e| e.to_string())
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|e| e.to_string()));
    Ok(LoopLabReply { status, report })
}

fn poll_looplab(pending: &mut Option<PendingLoopLab>) -> Option<Result<LoopLabReply, String>> {
    let result = match pending.as_mut()?.get_mut().unwrap().try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => Err("Не получен ответ от команды LoopLab".into()),
    };
    *pending = None;
    Some(result)
}

fn looplab_launch(value: &serde_json::Value) -> (Option<String>, String) {
    let status = value.get("status").and_then(|value| value.as_str()).unwrap_or("failed");
    let launch = value.get("launch");
    let url = launch
        .and_then(|value| value.get("ui_url"))
        .and_then(|value| value.as_str())
        .map(str::to_owned);
    let failed = launch.is_some_and(|value| value.get("ok").and_then(|value| value.as_bool()) != Some(true))
        || value
            .get("submission")
            .is_some_and(|value| value.get("ok").and_then(|value| value.as_bool()) != Some(true));
    let detail = value
        .get("error")
        .or_else(|| launch.and_then(|value| value.get("message")))
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let message = match status {
        "submitted" if !failed => "Кандидат в очереди LoopLab".into(),
        "started" if !failed => "Loop Lab запущен и ждёт решения внешнего агента.".into(),
        "validated" if !failed => "Loop Lab: задача проверена, запуск не выполнялся.".into(),
        _ if detail.is_empty() => "Loop Lab: запуск или отправка кандидата не завершились.".into(),
        _ => format!("Loop Lab: {}", detail.chars().take(400).collect::<String>()),
    };
    (url, message)
}

fn submitted_run(value: &serde_json::Value) -> Option<SubmittedRun> {
    if value["status"].as_str()? != "submitted"
        || !value["launch"]["ok"].as_bool()?
        || !value["submission"]["ok"].as_bool()?
    {
        return None;
    }
    let id = value["launch"]["run_id"].as_str()?;
    (!id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')))
    .then(|| SubmittedRun {
        id: id.into(),
        generation: value["launch"]["generation"].as_str()
            .filter(|value| !value.is_empty()).map(str::to_owned),
    })
}

fn open_url(url: &str) -> Result<(), String> {
    if url.len() > 2048 || !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("Loop Lab не вернул корректный HTTP(S) URL".into());
    }
    #[cfg(windows)]
    let mut command = Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut command = Command::new("xdg-open");
    command.arg(url).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

fn open(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err("Файл ещё не появился в папке прогона".into());
    }
    #[cfg(windows)]
    let mut command = Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut command = Command::new("xdg-open");
    command.arg(path).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

fn open_run_file(run: &Path, file: &Path) -> Result<(), String> {
    let root = run.canonicalize().map_err(|e| e.to_string())?;
    let file = root.join(file).canonicalize().map_err(|e| e.to_string())?;
    if !file.starts_with(&root)
        || !matches!(
            file.extension().and_then(|value| value.to_str()),
            Some("ron" | "csv" | "json" | "jsonl" | "log" | "tsv" | "txt")
        )
    {
        return Err(
            "Файл находится вне прогона или имеет неизвестный формат. Откройте папку прогона."
                .into(),
        );
    }
    open(&file)
}

impl Training {
    fn watched_campaign_details(&self) -> Option<&campaign::Details> {
        if !self.watching_selected_campaign() {
            return None;
        }
        self.campaign_details.as_ref()
    }

    fn external_scoring(&self) -> Option<campaign::Scoring> {
        let attempt = self.watch_node?;
        self.watched_campaign_details()?.scoring.get(&attempt).copied()
    }

    fn external_forecast_check(&self) -> Option<&campaign::ForecastCheck> {
        let check = self.watched_campaign_details()?.forecast_check.as_ref()?;
        (Some(check.attempt) == self.watch_node).then_some(check)
    }

    fn external_walking_check(&self) -> Option<&campaign::WalkingCheck> {
        let check = self.watched_campaign_details()?.walking_check.as_ref()?;
        (Some(check.attempt) == self.watch_node).then_some(check)
    }

    fn visible_replay_page(&self) -> Option<&campaign::Details> {
        self.campaign_details.as_ref()
            .filter(|details| !details.loading && details.replay_page == self.campaign_replay_page)
    }

    fn drive_first_replay(&mut self, lab: &mut Laboratory, scene: &mut Scene) -> bool {
        let mut changed = match self.open_first_attempt() {
            Ok(opened) => opened,
            Err(error) => {
                self.notice = error;
                self.auto_watch = false;
                true
            }
        };
        if changed && self.spatial.open {
            lab.training_open = true;
        }
        if self.pending_replay.is_some() {
            let comparison = self.comparison_tick(lab);
            let probe = match self.pending_replay.as_ref() {
                Some(ReplaySource::Battle(sample)) => sample.probe.as_ref(),
                _ => None,
            };
            if lab.training_capture && comparison.is_some()
                && (probe.is_some() || matches!(&self.pending_replay, Some(ReplaySource::Campaign(..))))
                && std::env::var_os("RTS_ML_CAPTURE_UNSEEN_SWITCH_TICK").is_some()
            {
                if let Some(tick) = lab.replay.position {
                    println!("TRAINING_PAIR_SWITCH tick={tick}");
                }
            }
            let start = if let Some(elapsed) = comparison {
                TrainingStart::Compare { elapsed, trace: lab.training_watch.show_decisions,
                    supports: lab.training_watch.show_supports }
            } else if let Some(capture) = lab.training_capture.then(capture_decision).flatten() {
                TrainingStart::Compare { elapsed: capture.unsigned_abs(), trace: false,
                    supports: std::env::var_os("RTS_ML_CAPTURE_WATCH_SUPPORTS").is_some() }
            } else if let Some(probe) = probe.filter(|_| !lab.training_capture_play()) {
                TrainingStart::Compare { elapsed: probe.tick, trace: false, supports: false }
            } else if lab.training_capture
                && !lab.training_capture_play()
                && std::env::var_os("RTS_ML_CAPTURE_REPLAY_END").is_some()
            {
                TrainingStart::Last
            } else {
                TrainingStart::First
            };
            if let Err(error) = self.start_replay_load(start, ReplayLoadOrigin::Training) {
                self.notice = error;
                self.auto_watch = false;
            } else if comparison.is_some() && !scene.paused {
                lab.replay_motion(scene, super::LabAction::Pause);
            }
            changed = true;
        }
        if self
            .replay_load
            .as_ref()
            .is_some_and(|load| load.origin == ReplayLoadOrigin::Training)
        {
            let first = self.replay_load.as_ref().and_then(|load| load.recording.clone());
            if let Some(result) = self.poll_replay_load() {
                self.notice.clear();
                let keep_sheet = lab.training_open && match &first {
                    Some(ReplaySource::Battle(sample)) => sample.run == self.selected.path,
                    Some(ReplaySource::Campaign(next, _)) => self.campaign_visible()
                        && self.campaign_details.as_ref().is_some_and(|details| details.replays.contains(next))
                        || lab.training_sample.as_ref().and_then(|sample| sample.campaign.as_ref())
                            .is_some_and(|current| current.is_counterpart(next)),
                    None => false,
                };
                match result.and_then(|(replay, sample)| lab.open_training_replay(replay, sample)) {
                    Err(error) => {
                        self.notice = error;
                        match first {
                            Some(ReplaySource::Battle(sample)) if self.auto_watch && sample.follow
                                && sample.run == self.selected.path && sample.attempt == self.watch_node =>
                            {
                                self.bad_first_attempts.insert(sample.path);
                            }
                            Some(ReplaySource::Campaign(recording, true)) if self.auto_watch => {
                                self.bad_first_checks.push(recording);
                            }
                            _ => self.auto_watch = false,
                        }
                        if self.auto_watch && self.bad_first_attempts.len() + self.bad_first_checks.len() >= MAX_WATCH_FAILURES {
                            self.auto_watch = false;
                            self.notice.push_str(" · ");
                            self.notice.push_str(WATCH_FAILURE_LIMIT);
                        }
                    }
                    Ok(()) => {
                        if keep_sheet {
                            lab.training_open = true;
                            if !self.details_visible()
                                && matches!(&first, Some(ReplaySource::Battle(sample)) if sample.follow)
                            {
                                self.select_tab(Tab::Curves);
                                self.details_open = true;
                            }
                            lab.training_watch.show_metrics = self.details_visible()
                                || lab.training_sample.as_ref().is_some_and(BattleSample::archived);
                        }
                        if self.tab == Tab::Courses {
                            let displayed_course = self.course.or_else(|| {
                                self.selected.courses.first_key_value().map(|(&id, _)| id)
                            });
                            if let Some(role) = lab.training_sample.as_ref()
                                .filter(|sample| sample.walking && sample.verification && sample.run == self.selected.path)
                                .and_then(|sample| self.selected.attempts.get(&sample.path))
                                .filter(|attempt| attempt.course == displayed_course)
                                .and_then(|attempt| attempt.candidate.as_deref())
                            {
                                match role {
                                    "start" => self.course_point = Some(0),
                                    "candidate" => self.course_point = None,
                                    _ => {}
                                }
                            }
                        }
                        if self.auto_watch && lab.training_sample.as_ref().is_some_and(|sample| sample.follow) {
                            let status = &mut lab.training_watch;
                            status.failures = self.bad_first_attempts.len() + self.bad_first_checks.len();
                            status.skipped_checks.clone_from(&self.bad_first_checks);
                        }
                        self.auto_watch = false;
                        if lab.training_capture && std::env::var_os("RTS_ML_CAPTURE_WATCH_SHEET").is_some() {
                            lab.training_open = true;
                        }
                    }
                }
                changed = true;
            }
        }
        changed
    }

    fn cancel_replay_load(&mut self) {
        self.pending_replay = None;
        if self
            .replay_load
            .take()
            .is_some_and(|load| load.origin == ReplayLoadOrigin::Training)
        {
            self.notice.clear();
        }
    }

    fn comparison_tick(&self, lab: &Laboratory) -> Option<u32> {
        let next = self.pending_replay.as_ref()?;
        let current = lab.training_sample.as_ref()?;
        if lab.training_watch.failed_playback || lab.training_replay_pending.is_some()
            || lab.replay.target.is_some()
        {
            return None;
        }
        if let ReplaySource::Campaign(next, _) = next {
            if !current.campaign.as_ref().is_some_and(|before| before.is_counterpart(next)) {
                return None;
            }
            return lab.replay.position?.checked_sub(lab.replay.bounds()?.0);
        }
        let ReplaySource::Battle(next) = next else { return None };
        if current.probe.is_some() || next.probe.is_some() {
            if !current.same_run(next) || self.probe_counterpart(current) != Some(next.index) {
                return None;
            }
            return lab.replay.position?.checked_sub(lab.replay.bounds()?.0);
        }
        if !current.verification || !next.verification || !current.same_run(next)
            || current.run != self.selected.path || current.path == next.path
        {
            return None;
        }
        let before = self.selected.attempts.get(&current.path)?;
        let after = self.selected.attempts.get(&next.path)?;
        let same_case = if current.walking && next.walking {
            before.course.is_some() && before.course == after.course
        } else {
            !current.walking && !next.walking && before.arena.is_some() && before.side.is_some()
                && before.arena == after.arena && before.side == after.side
        };
        if !same_case || before.candidate.is_none() || after.candidate.is_none() || before.candidate == after.candidate {
            return None;
        }
        let (start, _) = lab.replay.bounds()?;
        lab.replay.position?.checked_sub(start)
    }

    fn capture_comparison_switch(&mut self, lab: &mut Laboratory) -> bool {
        let Some(tick) = std::env::var("RTS_ML_CAPTURE_UNSEEN_SWITCH_TICK").ok()
            .and_then(|value| value.parse::<u32>().ok()) else { return false };
        if self.pending_replay.is_some() || self.replay_load.is_some() {
            return false;
        }
        let Some(at) = lab.replay.position.filter(|&at| at >= tick) else { return false };
        if let Some(sample) = lab.training_sample.as_ref().filter(|sample| sample.probe.is_some()) {
            if !sample.rules_control && lab.training_watch.command.is_none()
                && lab.training_watch.allows(WatchAction::Pair)
            {
                lab.training_watch.command = Some(WatchAction::Pair);
            }
            return false;
        }
        if let Some(recording) = lab.training_sample.as_ref().and_then(|sample| sample.campaign.as_ref()) {
            let source = if std::env::var("RTS_ML_CAPTURE_COURSE_SWITCH_ROLE").as_deref() == Ok("candidate") {
                campaign::ReplayRole::Rules
            } else {
                campaign::ReplayRole::Candidate
            };
            if recording.role() == Some(source)
                && lab.training_watch.command.is_none() && lab.training_watch.allows(WatchAction::Pair)
            {
                lab.training_watch.command = Some(WatchAction::Pair);
            }
            return false;
        }
        let Some(attempt) = lab.training_sample.as_ref().and_then(|sample| self.selected.attempts.get(&sample.path)) else { return false };
        if attempt.candidate.as_deref() != Some("candidate") {
            return false;
        }
        let index = if let Some(course) = attempt.course {
            let role = std::env::var("RTS_ML_CAPTURE_COURSE_SWITCH_ROLE").unwrap_or_else(|_| "rules".into());
            self.course_check(course, &role).map(|(index, _)| index)
        } else {
            attempt.arena.as_deref().zip(attempt.side.as_deref())
                .and_then(|(arena, side)| self.unseen_replay(self.unseen_reference().0, arena, side))
        };
        let Some(index) = index else { return false };
        if self.action(Action::BattleSample(index)).is_err() {
            return false;
        }
        println!("TRAINING_PAIR_SWITCH tick={at}");
        true
    }

    fn start_replay_load(&mut self, start: TrainingStart, origin: ReplayLoadOrigin) -> Result<(), String> {
        let Some(recording) = self.pending_replay.take() else {
            return Ok(());
        };
        let (sender, receiver) = mpsc::channel();
        let artifact = recording.clone();
        std::thread::Builder::new()
            .name("looplab-replay".into())
            .spawn(move || {
                let result = artifact.prepare(start);
                let _ = sender.send(result);
            })
            .map_err(|error| error.to_string())?;
        self.replay_load = Some(ReplayLoad {
            recording: Some(recording),
            receiver: Mutex::new(receiver),
            origin,
        });
        if origin == ReplayLoadOrigin::Training {
            self.notice = "Проверка и загрузка записи боя…".into();
        }
        Ok(())
    }

    fn poll_replay_load(&mut self) -> Option<Result<(Replay, Option<BattleSample>), String>> {
        let load = self.replay_load.as_mut()?;
        let result = match load.receiver.get_mut().unwrap().try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("Не удалось загрузить запись боя".into()),
        };
        let load = self.replay_load.take()?;
        let recording = load.recording?;
        let sample = match recording {
            ReplaySource::Campaign(recording, follow) => self
                .campaign_details
                .as_ref()
                .and_then(|details| details.replays.iter().position(|item| item == &recording))
                .and_then(|index| self.campaign_sample(index))
                .map(|mut sample| {
                    sample.follow = follow;
                    sample
                })
                .map(Some)?,
            ReplaySource::Battle(recording) => {
                let current = if let Some(ordinal) = recording.live {
                    self.live_sample(ordinal, recording.follow)
                        .filter(|latest| latest.path == recording.path && latest.same_run(&recording)
                            && latest.attempt == recording.attempt)
                } else {
                    self.battle_sample(recording.index, recording.follow)
                        .filter(|latest| *latest == recording)
                };
                let Some(sample) = current else {
                    return Some(Err("Запись боя больше не доступна".into()));
                };
                Some(sample)
            }
        };
        Some(result.and_then(|mut replay| {
            if let Some(progress) = sample.as_ref().and_then(|sample| sample.live)
                .and_then(|ordinal| self.selected.live_attempts.get(&ordinal))
            {
                replay.begin_live();
                replay.live_progress(progress.tick, progress.end_hash, progress.commands.as_deref(),
                                     progress.tactic_switches.as_deref())?;
            }
            Ok((replay, sample))
        }))
    }

    fn watch_phase(&self) -> String {
        if let Some((status, _)) = &self.selected.status {
            return match (self.selected.active_stage.as_str(), status.as_str()) {
                ("rl_verify", "complete") => "Проверка завершена",
                ("rl_verify", "cancelled" | "stopped") => "Проверка остановлена",
                ("rl_verify", "failed") => "Ошибка проверки",
                (_, "complete") => "Обучение завершено",
                (_, "cancelled") => "Обучение остановлено",
                (_, "failed") => "Ошибка обучения",
                _ => status,
            }.into();
        }
        if self.selected.activity == data::Activity::Stale {
            return "Пока нет свежих данных от тренера".into();
        }
        self.stage_progress()
            .unwrap_or_else(|| "Жду данные обучения".into())
    }

    fn active_stage(&self) -> Option<&data::Stage> {
        self.selected
            .stages
            .iter()
            .find(|stage| stage.id == self.selected.active_stage)
    }

    fn stage_progress(&self) -> Option<String> {
        let stage = self.active_stage()?;
        let name = view::training_stage_name(self, &stage.id);
        let step = self.selected.active_generation().map_or(stage.progress, |(step, _)| step);
        Some(if stage.total == 0 {
            format!("Этап · {name}")
        } else {
            format!("Этап · {name} {step}/{}", stage.total)
        })
    }

    fn cadence_indexes(&self, cadence: WatchCadence) -> impl DoubleEndedIterator<Item = usize> + '_ {
        let contact = self.contact_broadcast();
        self.selected
            .artifacts
            .iter()
            .enumerate()
            .filter_map(move |(index, artifact)| {
                let kind = artifact.4.as_str();
                let metadata = self.selected.attempts.get(&artifact.0);
                if contact && !(artifact.2 == "seeded_verify"
                    && metadata.is_some_and(|attempt| attempt.candidate.as_deref() == Some("candidate")))
                {
                    return None;
                }
                let matches = match cadence {
                    WatchCadence::All => is_attempt_kind(kind) || kind == "battle-preview",
                    WatchCadence::Every(every) => {
                        kind == "battle-preview"
                            || is_attempt_kind(kind)
                                && metadata.and_then(|m| m.ordinal).or_else(|| attempt_ordinal(&artifact.0)).is_some_and(|ordinal| {
                                    ordinal == 1 || every > 0 && ordinal % every as usize == 0
                                })
                    }
                    WatchCadence::Leaders => metadata.map_or(kind == "battle-preview", |m| m.leader),
                    WatchCadence::League => kind == "battle-league",
                    WatchCadence::Checks => false,
                };
                (matches && self.selected.retains_attempt(&artifact.0)).then_some(index)
            })
    }

    fn live_target(&self, after: Option<usize>, status: &WatchControls) -> Option<(usize, usize)> {
        let mut waiting = self
            .cadence_indexes(status.cadence.unwrap_or(WatchCadence::All))
            .filter(|&index| {
                after.is_none_or(|current| index > current) && !status.skipped_bad.contains(&index)
            });
        let next = waiting.next()?;
        let mut newest = next;
        let mut count = 0;
        for index in waiting {
            count += 1;
            newest = index;
        }
        Some(if count > 1 {
            (newest, count)
        } else {
            (next, 0)
        })
    }

    fn fail_watch(lab: &mut Laboratory, error: String, automatic: Option<usize>) {
        if let Some(index) = automatic {
            if index != usize::MAX {
                lab.training_watch.skipped_bad.insert(index);
            }
            Self::record_watch_failure(lab, error);
            return;
        }
        lab.training_watch.error = error;
        if let Some(sample) = &mut lab.training_sample {
            sample.follow = false;
        }
    }

    fn fail_live_watch(lab: &mut Laboratory, error: String, live_path: PathBuf, automatic: bool) {
        if automatic {
            lab.training_watch.skipped_live.insert(live_path);
            let transient_missing = error.contains("No such file")
                || error.contains("cannot find the file")
                || error.contains("не удается найти указанный файл")
                || error.contains("os error 2");
            if transient_missing {
                return;
            }
            Self::record_watch_failure(lab, error);
            return;
        }
        Self::fail_watch(lab, error, None);
    }

    fn record_watch_failure(lab: &mut Laboratory, error: String) {
        let status = &mut lab.training_watch;
        status.error = error;
        status.failures += 1;
        if status.failures >= MAX_WATCH_FAILURES {
            if let Some(sample) = &mut lab.training_sample {
                sample.follow = false;
            }
            status.error.push_str(" · ");
            status.error.push_str(WATCH_FAILURE_LIMIT);
        }
    }

    fn campaign_check(
        &self,
        desired: Option<campaign::NodeAttempt>,
        skipped: &[campaign::ReplayArtifact],
    ) -> Option<campaign::ReplayArtifact> {
        let campaign = self.selected_campaign()?;
        if self.watch_campaign.as_ref() != Some(&campaign.id) {
            return None;
        }
        self.watched_campaign_details()?
            .replays
            .iter()
            .find(|recording| {
                desired.is_none_or(|attempt| attempt.node == recording.node
                    && attempt.attempt == recording.attempt) && !skipped.contains(recording)
            })
            .cloned()
    }

    fn skip_campaign_check(lab: &mut Laboratory, recording: campaign::ReplayArtifact, error: String) {
        lab.training_watch.skipped_checks.push(recording);
        Self::record_watch_failure(lab, error);
    }

    fn refresh_ticks(&self, sample: &BattleSample, status: &mut WatchControls) {
        use crate::panel::theme;
        let archive = self
            .campaign_details
            .as_ref()
            .map_or(&[][..], |details| details.replays.as_slice());
        let key = (
            self.selected.cursor,
            sample.run.clone(),
            sample.index,
            sample.archived(),
            archive.len(),
            status.cadence,
        );
        if status.tick_key.as_ref() == Some(&key) {
            return;
        }
        status.tick_key = Some(key);
        status.has_training = self.battle_samples(false).next().is_some();
        status.has_league = self.battle_samples(true).next().is_some();
        status.has_checks = !archive.is_empty();
        let entries: Vec<_> = if sample.archived() {
            archive
                .iter()
                .enumerate()
                .map(|(index, replay)| (index, replay.label.as_str()))
                .collect()
        } else {
            self.cadence_indexes(status.cadence.unwrap_or(WatchCadence::All))
                .map(|index| (index, self.selected.artifacts[index].1.as_str()))
                .collect()
        };
        status.has_previous = entries.first().is_some_and(|(index, _)| *index < sample.index);
        status.has_next = entries.last().is_some_and(|(index, _)| *index > sample.index);
        status.current = entries
            .iter()
            .position(|(index, _)| *index == sample.index)
            .map_or(0, |i| i + 1);
        status.total = entries.len();
        let slots = entries.len().min(ATTEMPT_TICKS);
        status.ticks.clear();
        for slot in 0..slots {
            let length = entries.len();
            let bucket = &entries[slot * length / slots..(slot + 1) * length / slots];
            let &(index, label) = bucket
                .iter()
                .find(|(index, _)| *index == sample.index)
                .unwrap_or_else(|| bucket.last().unwrap());
            let metadata = (!sample.archived()).then(|| {
                self.selected.attempts.get(&self.selected.artifacts[index].0)
            }).flatten();
            let color = if index == sample.index {
                theme::TEXT
            } else if metadata.is_some_and(|m| m.leader) {
                theme::CYAN
            } else if let Some(outcome) = metadata.and_then(|m| m.outcome) {
                match outcome {
                    1 => theme::CYAN,
                    -1 => theme::DANGER,
                    _ => theme::INSTRUMENT,
                }
            } else if label.contains("· победа") {
                theme::CYAN
            } else if label.contains("· поражение") {
                theme::DANGER
            } else if label.contains("· ничья") {
                theme::INSTRUMENT
            } else {
                theme::MUTED
            };
            status.ticks.push((index, color));
        }
    }

    fn advance_battle_watch(&mut self, lab: &mut Laboratory, scene_paused: bool) {
        let Some(sample) = lab.training_sample.as_mut() else {
            return;
        };
        let status = &mut lab.training_watch;
        if let Some(ordinal) = sample.live.filter(|_| !status.failed_playback && sample.run == self.selected.path
            && sample.attempt == self.watch_node)
        {
            if let Some(progress) = self.selected.live_attempts.get(&ordinal) {
                if let Err(error) = lab.replay.live_progress(progress.tick, progress.end_hash,
                    progress.commands.as_deref(), progress.tactic_switches.as_deref()) {
                    lab.report_playback_failure(error);
                    return;
                }
                status.live_reward = progress.reward;
                if sample.tactical_decisions.len() != progress.tactical_decisions.len() {
                    sample.tactical_decisions.clone_from(&progress.tactical_decisions);
                }
                if status.walking_decisions.len() != progress.walking_decisions.len() {
                    status.walking_decisions.clone_from(&progress.walking_decisions);
                }
                let at_end = lab.replay.position == Some(progress.tick)
                    && !lab.replay.playing && lab.replay.target.is_none();
                if progress.end_hash.is_some() && (at_end || status.metric_cursor != Some(self.selected.cursor)) {
                    let sealed_index = self.sealed_live_artifact(ordinal, progress);
                    let sealed_path = sealed_index
                        .map(|index| self.selected.artifacts[index].0.clone())
                        .unwrap_or_else(|| progress.path.with_file_name(format!("attempt-{ordinal:08}.rtsr")));
                    if let Some(metadata) = self.selected.attempts.get(&sealed_path) {
                        let raw = view::attempt_context(
                            &progress.stage,
                            progress.step,
                            metadata.split.as_deref(),
                            metadata.score,
                            progress.split.is_some() || sample.walking,
                            metadata.variant.or(progress.variant),
                        );
                        let stage_title = view::training_stage_name(self, &progress.stage);
                        let default_title = view::stage_name(&progress.stage);
                        sample.context = if progress.stage == "rl_walk" && stage_title != default_title {
                            raw.replacen(default_title, stage_title, 1)
                        } else {
                            raw
                        };
                    }
                    if at_end {
                        if let Some(mut sealed) =
                            sealed_index.and_then(|index| self.battle_sample(index, sample.follow))
                        {
                            sealed.candidate_side = sealed.candidate_side.or(sample.candidate_side);
                            sealed.opening_choice = sealed.opening_choice.or_else(|| sample.opening_choice.clone());
                            if !sealed.tactical_decisions.starts_with(&sample.tactical_decisions) {
                                sealed.tactical_decisions.clone_from(&sample.tactical_decisions);
                            }
                            *sample = sealed;
                        }
                    }
                }
            }
        }
        if sample.walking && sample.reinforcement && !sample.live() {
            let decisions = sample.campaign.as_ref().and_then(|recording| recording.walking.as_ref())
                .map(|walking| &walking.decisions).or_else(|| {
                    if sample.run != self.selected.path || sample.attempt != self.watch_node {
                        return None;
                    }
                    self.selected.attempts.get(&sample.path)?.walking_decisions.as_ref()
                });
            if let Some(decisions) = decisions {
                if status.walking_decisions != *decisions {
                    status.walking_decisions.clone_from(decisions);
                }
            }
        }
        if let Some(recording) = &sample.campaign {
            if let Some(index) = self
                .campaign_details
                .as_ref()
                .and_then(|details| details.replays.iter().position(|item| item == recording))
            {
                sample.index = index;
            }
        }
        let archived = sample.archived();
        let latest = self.watch_node.or_else(|| self.watched_campaign_details()?.latest_attempt);
        let newer_attempt = sample.attempt.zip(latest).is_some_and(|(sample, latest)| latest > sample);
        let same_run = sample.run == self.selected.path && sample.attempt == self.watch_node;
        let rolling_live = self.rolling_live();
        let handoff = !archived
            && sample.follow
            && !same_run
            && self.watch_campaign.is_some()
            && self
                .selected
                .path
                .ancestors()
                .nth(3)
                .is_some_and(|campaign| sample.run.starts_with(campaign));
        let associated = if archived {
            self.selected_campaign()
                .is_some_and(|campaign| campaign.path == sample.run)
                && (sample.follow && newer_attempt
                    || self.campaign_details.as_ref().and_then(|details| details.replays.get(sample.index))
                        == sample.campaign.as_ref())
        } else {
            same_run || handoff
        };
        if status.target_run.0 != self.selected.path || status.target_run.1 != self.watch_node {
            status.target_run.0.clone_from(&self.selected.path);
            status.target_run.1 = self.watch_node;
            status.tick_key = None;
            status.target = None;
            status.metric_cursor = None;
            status.skipped_bad.clear();
            status.skipped_live.clear();
        }
        status.archived = archived;
        if !archived {
            status.show_metrics = lab.training_open && self.details_visible();
        }
        let counterpart = if associated {
            sample.campaign.as_ref().map_or_else(
                || self.local_counterpart(sample),
                |artifact| self.campaign_counterpart(artifact),
            )
        } else {
            None
        };
        status.has_pair = counterpart.is_some();
        status.live_run = !archived && same_run && self.selected.status.is_none()
            && self.selected.activity == data::Activity::Recent;
        if !archived && same_run && !sample.verification {
            if status.metric_cursor != Some(self.selected.cursor) {
                status.metric_cursor = Some(self.selected.cursor);
                status.metric = view::latest_metric(&self.selected);
            }
        } else {
            status.metric.clear();
            status.metric_cursor = None;
        }
        status.cadence.get_or_insert_with(|| if archived && !sample.follow {
            WatchCadence::Checks
        } else if sample.league {
            WatchCadence::League
        } else {
            match self.manifest_for(&self.selected).and_then(|manifest| manifest.parameters.watch_every) {
                Some(10) => WatchCadence::Every(10),
                Some(0) if self.cadence_indexes(WatchCadence::Leaders).next().is_some() => WatchCadence::Leaders,
                _ => WatchCadence::All,
            }
        });
        if associated && !handoff {
            self.refresh_ticks(sample, status);
        }
        status.phase = if sample.live() && !lab.replay.live_unsealed() {
            "Попытка рассчитана · Досматриваем".into()
        } else if sample.live() && same_run
            && (self.selected.status.is_some() || self.selected.activity == data::Activity::Stale)
        {
            self.watch_phase()
        } else if sample.live() && lab.replay.live_waiting() {
            "Жду следующий кадр симуляции".into()
        } else if sample.live() {
            "Идёт симуляция".into()
        } else if archived {
            "Запись проверки LoopLab".into()
        } else if let Some(attempt) = sample.attempt {
            let phase = if handoff { "Доигрываю предыдущую запись" } else { "Воспроизведение" };
            format!("Узел LoopLab №{} · запуск {} · {phase}", attempt.node, attempt.attempt.saturating_add(1))
        } else {
            "Воспроизведение".into()
        };
        status.waiting = false;
        let done = (status.failed_playback || lab
            .training_sample_done
            .is_some_and(|time| time.elapsed() >= Duration::from_secs(1)))
            && !status.scrubbing
            && !lab.replay.playing
            && lab.replay.target.is_none();
        let near_end =
            !status.scrubbing
                && lab.replay.playing
                && lab.replay.target.is_none()
                && lab.replay.bounds().zip(lab.replay.position).is_some_and(
                    |((start, end), pos)| {
                        let elapsed = u64::from(pos.saturating_sub(start));
                        elapsed * 5 >= u64::from(end.saturating_sub(start)) * 4
                    },
                );

        let mut manual = None;
        if let Some(command) = status.command.take() {
            match command {
                WatchAction::Metrics => {
                    status.show_metrics = !(status.show_metrics && lab.training_open);
                    if archived {
                        lab.training_open = status.show_metrics;
                        if status.show_metrics {
                            self.settings = false;
                            self.campaigns_open = true;
                            self.run_filter = RunFilter::LoopLab;
                        }
                    } else {
                        if status.show_metrics && !self.details_visible() {
                            self.select_tab(Tab::Curves);
                        }
                        lab.training_open = true;
                    }
                    self.details_open = !archived && status.show_metrics;
                }
                WatchAction::Supports if status.has_supports => {
                    status.show_supports = !status.show_supports;
                    if !status.show_supports {
                        status.support_camera_locked = false;
                        status.support_leg = None;
                    } else if scene_paused && !lab.replay.playing && !lab.replay.live_unsealed() {
                        if let Some(at) = lab.replay.target.or(lab.replay.position) {
                            let _ = lab.replay.seek_with_traces(at, true, status.show_decisions);
                        }
                    }
                }
                WatchAction::SupportCamera if status.allows(command) => {
                    status.support_camera_locked = !status.support_camera_locked;
                }
                WatchAction::SupportLeg(forward) if status.allows(command) => {
                    let last = status.support_leg_count - 1;
                    let next = match (forward, status.support_leg) {
                        (true, Some(leg)) if leg < last => leg + 1,
                        (false, Some(leg)) if leg > 0 => leg - 1,
                        (true, _) => 0,
                        (false, _) => last,
                    };
                    status.focus_support_leg(next);
                }
                WatchAction::SupportAllLegs if status.allows(command) => {
                    status.support_leg = None;
                }
                WatchAction::Decisions if status.has_battle => {
                    status.show_decisions = !status.show_decisions;
                    if status.show_decisions && scene_paused && !lab.replay.playing && !lab.replay.live_unsealed() {
                        if let Some(at) = lab.replay.target.or(lab.replay.position) {
                            let _ = lab.replay.seek_with_traces(at, status.show_supports, true);
                        }
                    }
                }
                WatchAction::Pair if status.allows(command) => {
                    manual = counterpart.and_then(|index| self.sample_source(sample, index));
                }
                WatchAction::Follow if status.allows(WatchAction::Follow) => {
                    sample.follow = !sample.follow;
                    status.error.clear();
                    status.failures = 0;
                    status.skipped_live.clear();
                    if sample.follow && !archived {
                        let current = sample.live.or_else(|| attempt_ordinal(&sample.path));
                        if rolling_live {
                            manual = self
                                .latest_broadcast_matching(true, status.cadence, &status.skipped_live)
                                .filter(|next| !same_run || next.live > current)
                                .map(ReplaySource::Battle);
                        }
                        if manual.is_none() {
                            let cadence = status.cadence.unwrap_or(WatchCadence::All);
                            let newest = self.cadence_indexes(cadence).last()
                                .filter(|&index| !same_run || index > sample.index);
                            if let Some(latest) = newest {
                                manual = self.sample_source(sample, latest);
                            } else if lab.replay.bounds()
                                .is_some_and(|(_, end)| lab.replay.position == Some(end))
                            {
                                lab.training_sample_done = Some(Instant::now());
                            }
                        }
                    }
                }
                WatchAction::Cadence(cadence) if status.allows(command) => {
                    status.cadence = Some(cadence);
                    status.error.clear();
                    if cadence == WatchCadence::Checks && !archived {
                        manual = self
                            .campaign_sample(0)
                            .and_then(|sample| sample.campaign.map(|recording| ReplaySource::Campaign(recording, false)));
                    } else if archived && cadence != WatchCadence::Checks {
                        manual = self
                            .cadence_indexes(cadence)
                            .last()
                            .and_then(|index| self.battle_sample(index, true))
                            .map(ReplaySource::Battle);
                    }
                }
                WatchAction::Tick(slot) if associated && !handoff => {
                    manual = status
                        .ticks
                        .get(slot)
                        .and_then(|(index, _)| self.sample_source(sample, *index));
                }
                WatchAction::Previous | WatchAction::Next | WatchAction::Latest if associated => {
                    if command == WatchAction::Latest && !archived {
                        sample.follow = true;
                        status.error.clear();
                        status.failures = 0;
                        status.skipped_live.clear();
                        if lab.replay.bounds().is_some_and(|(_, end)| lab.replay.position == Some(end)) {
                            lab.training_sample_done.get_or_insert_with(Instant::now);
                        }
                    }
                    let index = if archived {
                        self.adjacent_battle_sample(sample, command)
                    } else {
                        let cadence = status.cadence.unwrap_or(WatchCadence::All);
                        let mut indexes = self.cadence_indexes(cadence);
                        match command {
                            WatchAction::Previous => {
                                indexes.take_while(|&index| index < sample.index).last()
                            }
                            WatchAction::Next => indexes.find(|&index| index > sample.index),
                            _ => indexes
                                .last()
                                .filter(|&index| !same_run || index != sample.index),
                        }
                    };
                    manual = index.and_then(|index| self.sample_source(sample, index));
                }
                _ => {}
            }
            if manual.is_some() {
                if command == WatchAction::Pair {
                    self.pending_replay = manual;
                    return;
                }
                if let Some(ReplaySource::Battle(next)) = &mut manual {
                    next.follow = matches!(
                        command,
                        WatchAction::Follow | WatchAction::Latest | WatchAction::Cadence(_)
                    );
                }
                sample.follow = false;
                status.error.clear();
                status.failures = 0;
            }
        }
        let wanted = if sample.follow && associated && (!archived || newer_attempt) && (done || near_end) {
            let key = WatchTargetKey {
                artifact_count: self.selected.artifacts.len(),
                attempt_floor: self.selected.attempt_floor,
                cadence: status.cadence,
                after: same_run.then_some(sample.index),
                bad_count: status.skipped_bad.len(),
            };
            if status
                .target
                .as_ref()
                .is_none_or(|(previous, _)| *previous != key)
            {
                let desired = self.live_target(key.after, status);
                status.target = Some((key, desired));
            }
            status.target.as_ref().and_then(|(_, desired)| *desired)
        } else {
            None
        };
        let follow_current = rolling_live && !status.scrubbing && lab.replay.target.is_none()
            && (!scene_paused || lab.replay.live_waiting());
        let next_live = if (done || follow_current) && sample.follow && same_run
            && (!sample.live() || rolling_live)
            && matches!(lab.training_watch.cadence, Some(WatchCadence::All | WatchCadence::Every(_)))
        {
            let current = sample.live.or_else(|| attempt_ordinal(&sample.path));
            self.latest_broadcast_matching(
                rolling_live,
                lab.training_watch.cadence,
                &lab.training_watch.skipped_live,
            )
            .filter(|next| next.live > current)
        } else {
            None
        };

        if let Some(load) = &self.replay_load {
            if load.origin == ReplayLoadOrigin::Training {
                return;
            }
            let automatic = matches!(
                load.origin,
                ReplayLoadOrigin::Autoplay | ReplayLoadOrigin::Prefetch
            );
            let rolling_load = rolling_live && matches!(&load.recording,
                Some(ReplaySource::Battle(recording)) if recording.live());
            let loading_live_path = match &load.recording {
                Some(ReplaySource::Battle(recording))
                    if recording.live()
                        && recording.run == self.selected.path
                        && recording.attempt == self.watch_node =>
                {
                    Some(recording.path.clone())
                }
                _ => None,
            };
            let loading_index = match &load.recording {
                Some(ReplaySource::Battle(recording))
                    if !recording.live()
                        && recording.run == self.selected.path
                        && recording.attempt == self.watch_node =>
                {
                    Some(recording.index)
                }
                _ => None,
            };
            let loading_check = match &load.recording {
                Some(ReplaySource::Campaign(recording, true)) if load.origin == ReplayLoadOrigin::CampaignCheck => {
                    Some(recording.clone())
                }
                _ => None,
            };
            let current_target = match &load.recording {
                Some(ReplaySource::Battle(recording)) if recording.live() => {
                    next_live.as_ref().is_some_and(|next| next.run == recording.run
                        && next.attempt == recording.attempt && next.path == recording.path && next.live == recording.live)
                }
                _ => wanted.map(|(index, _)| index) == loading_index,
            };
            if manual.is_some()
                || !associated
                || loading_check.is_some() && !sample.follow
                || automatic && (!sample.follow || (done || rolling_load) && !current_target)
            {
                self.cancel_replay_load();
            } else if load.origin == ReplayLoadOrigin::Prefetch && !done {
                return;
            }
            if let Some(result) = self.poll_replay_load() {
                match result {
                    Ok((replay, next)) => {
                        let sheet_open = lab.training_open;
                        let cadence = lab.training_watch.cadence;
                        let mut skipped = lab.training_watch.skipped;
                        let failures = lab.training_watch.failures;
                        let target_run = std::mem::take(&mut lab.training_watch.target_run);
                        let target = lab.training_watch.target.take();
                        let skipped_bad = std::mem::take(&mut lab.training_watch.skipped_bad);
                        let skipped_live = std::mem::take(&mut lab.training_watch.skipped_live);
                        let skipped_checks = std::mem::take(&mut lab.training_watch.skipped_checks);
                        match lab.open_training_replay(replay, next) {
                            Ok(()) => {
                                if automatic {
                                    skipped += wanted.map_or(0, |(_, count)| count);
                                }
                                lab.training_open = sheet_open;
                                let watch = &mut lab.training_watch;
                                watch.show_metrics = if watch.archived {
                                    sheet_open
                                } else {
                                    sheet_open && self.details_visible()
                                };
                                watch.cadence = cadence;
                                watch.skipped = skipped;
                                watch.failures = failures;
                                watch.target_run = target_run;
                                watch.target = target;
                                watch.skipped_bad = skipped_bad;
                                watch.skipped_live = skipped_live;
                                watch.skipped_checks = skipped_checks;
                            }
                            Err(error) => {
                                let watch = &mut lab.training_watch;
                                watch.cadence = cadence;
                                watch.skipped = skipped;
                                watch.failures = failures;
                                watch.target_run = target_run;
                                watch.target = target;
                                watch.skipped_bad = skipped_bad;
                                watch.skipped_live = skipped_live;
                                watch.skipped_checks = skipped_checks;
                                if let Some(recording) = loading_check {
                                    Self::skip_campaign_check(lab, recording, error);
                                } else if let Some(live_path) = loading_live_path {
                                    Self::fail_live_watch(lab, error, live_path, automatic);
                                } else {
                                    Self::fail_watch(lab, error, loading_index.filter(|_| automatic));
                                }
                            }
                        }
                    }
                    Err(error) => {
                        if let Some(recording) = loading_check {
                            Self::skip_campaign_check(lab, recording, error);
                        } else if let Some(live_path) = loading_live_path {
                            Self::fail_live_watch(lab, error, live_path, automatic);
                        } else {
                            Self::fail_watch(lab, error, loading_index.filter(|_| automatic));
                        }
                    }
                }
                lab.training_watch.loading = false;
                return;
            }
            if self.replay_load.is_some() && manual.is_none() {
                lab.training_watch.loading = done || !automatic;
                return;
            }
        }

        let check = if done && sample.follow && associated && wanted.is_none() {
            let after = if archived {
                latest.filter(|_| newer_attempt)
                    .or(sample.attempt.filter(|_| lab.training_watch.failed_playback))
            } else {
                sample.attempt
            };
            after.and_then(|attempt| self.campaign_check(Some(attempt), &lab.training_watch.skipped_checks))
                .or_else(|| {
                    if handoff {
                        latest.and_then(|attempt| self.campaign_check(Some(attempt), &lab.training_watch.skipped_checks))
                    } else {
                        None
                    }
                })
        } else {
            None
        };
        let target = manual
            .map(|source| (source, ReplayLoadOrigin::Watch))
            .or_else(|| next_live.map(|sample| (ReplaySource::Battle(sample), ReplayLoadOrigin::Autoplay)))
            .or_else(|| {
                let (index, _) = wanted?;
                let origin = if done {
                    ReplayLoadOrigin::Autoplay
                } else {
                    ReplayLoadOrigin::Prefetch
                };
                self.battle_sample(index, true)
                    .map(|sample| (ReplaySource::Battle(sample), origin))
            })
            .or_else(|| {
                check.clone().map(|recording| (ReplaySource::Campaign(recording, true), ReplayLoadOrigin::CampaignCheck))
            });
        if let Some((source, origin)) = target {
            let live_path = match &source {
                ReplaySource::Battle(next) if next.live() => Some(next.path.clone()),
                _ => None,
            };
            let index = match &source {
                ReplaySource::Battle(next) if !next.live() => Some(next.index),
                _ => None,
            };
            self.pending_replay = Some(source);
            if let Err(error) = self.start_replay_load(TrainingStart::First, origin) {
                if let Some(recording) = check.filter(|_| origin == ReplayLoadOrigin::CampaignCheck) {
                    Self::skip_campaign_check(lab, recording, error);
                } else if let Some(live_path) = live_path {
                    Self::fail_live_watch(lab, error, live_path, origin != ReplayLoadOrigin::Watch);
                } else {
                    Self::fail_watch(lab, error, index.filter(|_| origin != ReplayLoadOrigin::Watch));
                }
            }
            lab.training_watch.loading =
                origin != ReplayLoadOrigin::Prefetch && self.replay_load.is_some();
        } else if sample.follow && done && associated {
            let local_done = self.watch_campaign.is_none()
                && self.selected.caught_up && self.selected.status.is_some();
            let campaign_done = self.watched_campaign_details().is_some_and(|details| details.finished);
            if local_done || campaign_done {
                if lab.training_capture {
                    lab.training_capture_ready = true;
                }
            } else {
                lab.training_watch.waiting = true;
            }
        }
    }

}

pub(super) fn capture_decision() -> Option<i32> {
    std::env::var("RTS_ML_CAPTURE_WATCH_DECISION").ok()?.parse().ok()
}

pub(super) fn record_failed_playback(lab: &mut Laboratory, error: String) {
    lab.training_watch.failed_playback = true;
    if let Some(recording) = lab.training_sample.as_ref().and_then(|sample| sample.campaign.clone()) {
        Training::skip_campaign_check(lab, recording, error);
    } else {
        Training::record_watch_failure(lab, error);
    }
    lab.notice.clone_from(&lab.training_watch.error);
}

impl ReplaySource {
    fn prepare(&self, start: TrainingStart) -> Result<Replay, String> {
        match self {
            Self::Campaign(recording, _) => {
                let path = recording.path().ok_or("Запись боя больше не доступна")?;
                Replay::prepare_training(&path, recording.wire_checksum, recording.sha256, start)
            }
            Self::Battle(sample) => {
                let run = sample.run.canonicalize().map_err(|error| error.to_string())?;
                let path = match (run.join(&sample.path).canonicalize(), sample.live) {
                    (Err(error), Some(ordinal)) if error.kind() == std::io::ErrorKind::NotFound =>
                        run.join(sample.path.with_file_name(format!("attempt-{ordinal:08}.rtsr"))).canonicalize(),
                    (resolved, _) => resolved,
                }.map_err(|error| error.to_string())?;
                if !path.starts_with(run) || path.extension().and_then(|ext| ext.to_str()) != Some("rtsr") {
                    return Err("Запись боя находится вне папки прогона или имеет неизвестный формат".into());
                }
                let sha256 = sample.sha256.as_deref().map(|hash| {
                    super::replay_digest::parse_hex(hash)
                        .ok_or("Некорректная контрольная сумма записи")
                }).transpose()?;
                Replay::prepare_training(&path, None, sha256, start)
            }
        }
    }
}

pub(super) fn build(commands: &mut Commands, camera: Entity, font: &TextFont) {
    let mut training = Training::new(font.clone());
    training.spatial.cameras = Some(spatial::cameras(commands));
    commands.insert_resource(training);
    spawn_sheet(commands, camera);
}

fn spawn_sheet(commands: &mut Commands, camera: Entity) {
    let root = commands.spawn((
        UiTargetCamera(camera),
        GlobalZIndex(150),
        panel::LayoutOnly,
        Pickable::IGNORE,
        BackgroundColor(Color::NONE),
        view::root(),
    )).id();
    let mut dock = || commands.spawn((
        Node { display: Display::Flex, ..view::root() },
        panel::LayoutOnly,
        Pickable::IGNORE,
        ChildOf(root),
    )).id();
    let sheet = Sheet { main: dock(), detail: dock(), spatial: dock() };
    commands.entity(root).insert(sheet);
}

pub fn keyboard(
    lab: Res<Laboratory>,
    mut training: Option<ResMut<Training>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut keyboard: MessageReader<KeyboardInput>,
) {
    let Some(training) = training
        .as_deref_mut()
        .filter(|training| lab.active() && lab.training_open && training.number_edit.is_some())
    else {
        keyboard.clear();
        return;
    };
    training.capture_number_keys(&mut keys, keyboard.read());
}

impl Training {
    fn capture_number_keys<'a>(
        &mut self,
        keys: &mut ButtonInput<KeyCode>,
        events: impl Iterator<Item = &'a KeyboardInput>,
    ) {
        let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        let ctrl = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
        if ctrl && keys.just_pressed(KeyCode::KeyQ) {
            return;
        }
        for event in events {
            self.number_input(event, shift, ctrl);
        }
        let consumed: Vec<_> = keys
            .get_pressed()
            .copied()
            .filter(|code| {
                !matches!(
                    code,
                    KeyCode::ShiftLeft
                        | KeyCode::ShiftRight
                        | KeyCode::ControlLeft
                        | KeyCode::ControlRight
                )
            })
            .collect();
        for code in consumed {
            keys.reset(code);
        }
        keys.clear();
    }
}

pub fn sync_numbers(
    training: Option<Res<Training>>,
    mut inputs: Query<(&view::NumberText, &mut Text), Without<view::NumberError>>,
    mut borders: Query<(Entity, &view::NumberBorder, &ComputedNode, &UiGlobalTransform, &mut BorderColor)>,
    mut errors: Query<(&view::NumberError, &mut Text, &mut Node)>,
    mut settings: Query<(&ComputedNode, &UiGlobalTransform, &mut ScrollPosition), With<view::SettingsScroll>>,
    mut revealed: Local<Option<Entity>>,
) {
    let Some(training) = training else { return };
    for (view::NumberText(field), mut text) in &mut inputs {
        if matches!(field, NumberField::Parameter(i) if *i >= training.trainers[training.trainer].options.len())
        {
            continue;
        }
        text.set_if_neq(Text::new(training.number_label(*field)));
    }
    let active = training.number_edit.as_ref().map(|edit| edit.field);
    if active.is_none() {
        *revealed = None;
    }
    for (entity, view::NumberBorder(field), bounds, transform, mut border) in &mut borders {
        let color = if training
            .number_error
            .as_ref()
            .is_some_and(|(bad, _)| bad == field)
        {
            panel::theme::DANGER
        } else if active == Some(*field) {
            panel::theme::CYAN
        } else {
            panel::theme::FRAME
        };
        border.set_if_neq(BorderColor::all(color));
        if active == Some(*field) && *revealed != Some(entity) && bounds.size().y > 0. {
            if let Ok((viewport, origin, mut scroll)) = settings.single_mut() {
                let center = transform.translation.y - origin.translation.y;
                let limit = (viewport.size().y - bounds.size().y).max(0.) * 0.5;
                let factor = viewport.inverse_scale_factor();
                let delta = (center - center.clamp(-limit, limit)) * factor;
                let max = ((viewport.content_size().y - viewport.size().y) * factor).max(0.);
                scroll.y = (scroll.y + delta).clamp(0., max);
                *revealed = Some(entity);
            }
        }
    }
    for (view::NumberError(field), mut text, mut node) in &mut errors {
        let error = training
            .number_error
            .as_ref()
            .filter(|(bad, _)| bad == field);
        let display = if error.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        if let Some((_, error)) = error {
            text.set_if_neq(Text::new(error));
        }
    }
}

pub(crate) struct ProgressRefresh {
    entity: Entity,
    cursor: data::JournalCursor,
    live_view: Option<usize>,
    waiting_for_live: bool,
    scoring: Option<campaign::Scoring>,
    updated: Instant,
}

pub fn sync_run_progress(
    mut commands: Commands,
    training: Option<Res<Training>>,
    lab: Res<Laboratory>,
    mut labels: Query<(Entity, &view::RunLabel, &mut Text, &mut Node, &mut TextColor)>,
    mut bars: Query<(&view::ProgressBar, &mut Node), (Without<view::RunLabel>, Without<view::LiveButton>)>,
    mut live_button: Query<(Entity, Has<bevy::ui::InteractionDisabled>, &mut view::ButtonColors,
        &mut BorderColor, &mut BackgroundColor), (With<view::LiveButton>, Without<view::RunLabel>)>,
    mut live_caption: Query<(&mut Text, &mut TextColor), (With<view::LiveCaption>, Without<view::RunLabel>)>,
    mut refreshed: Local<Option<ProgressRefresh>>,
) {
    let (Some(training), Some(entity)) = (training, labels.iter().find_map(|(entity, label, _, _, _)| {
        matches!(label, view::RunLabel::Progress | view::RunLabel::WalkingLive | view::RunLabel::BattleLive)
            .then_some(entity)
    })) else {
        *refreshed = None;
        return;
    };
    let cursor = training.selected.cursor;
    let scoring = training.external_scoring();
    let waiting_for_live = training.waiting_for_live();
    let live_view = lab.training_sample.as_ref().filter(|sample|
        sample.run == training.selected.path && sample.attempt == training.watch_node
            && !lab.training_watch.failed_playback && lab.training_watch.error.is_empty()
    ).and_then(|sample| sample.live.or_else(|| {
        (sample.reinforcement && sample.follow).then(|| attempt_ordinal(&sample.path)).flatten()
    }));
    if refreshed.as_ref().is_some_and(|last| {
        last.entity == entity && last.cursor == cursor && last.live_view == live_view
            && last.waiting_for_live == waiting_for_live && last.scoring == scoring
            && last.updated.elapsed() < Duration::from_millis(200)
    }) {
        return;
    }
    *refreshed = Some(ProgressRefresh { entity, cursor, live_view, waiting_for_live, scoring, updated: Instant::now() });
    let stage = training.active_stage();
    let training_fraction = stage
        .filter(|stage| stage.total > 0)
        .map(|stage| 100. * stage.progress.min(stage.total) as f32 / stage.total as f32);
    let fraction = match scoring {
        Some(campaign::Scoring::Checking(Some(pairs))) => Some(100. * pairs.done as f32 / pairs.total as f32),
        Some(campaign::Scoring::Evaluated(Some(_))) => Some(100.),
        Some(campaign::Scoring::Evaluated(None)) if training.external_forecast_check().is_some()
            || training.external_walking_check().is_some() => Some(100.),
        Some(_) => None,
        None => training_fraction,
    };
    let progress = scoring.map(|scoring| view::scoring_progress(&training, scoring)).or_else(|| stage.map(|stage| {
        let mut status = view::active_stage_title(&training, &stage.id);
        if let Some(evaluation) = view::evaluation_progress(&training.selected) {
            status.push_str(&format!(" · {evaluation}"));
        } else if let Some(progress) = view::stage_progress(&training, stage) {
            status.push_str(" · ");
            status.push_str(&progress);
        }
        if training.selected.status.is_none() && !training.watched_attempt_stopped()
            && training.selected.activity == data::Activity::Recent
        {
            if let Some(eta) = stage.eta() {
                let seconds = eta.as_secs().max(1);
                let estimate = if seconds >= 60 {
                    format!("{} мин {} с", seconds / 60, seconds % 60)
                } else {
                    format!("{seconds} с")
                };
                status.push_str(&format!(" · осталось ≈ {estimate}"));
            }
        }
        status
    }));
    let live = if let Ok((entity, disabled, mut colors, mut border, mut fill)) = live_button.single_mut() {
        let sample = training.live_entry();
        let live_ordinal = sample.as_ref().and_then(|sample| sample.live);
        let broadcasting = live_ordinal.filter(|ordinal| training.selected.live_attempts[ordinal].end_hash.is_none());
        let queued = waiting_for_live;
        let can_wait = training.can_await_broadcast();
        let can_open = sample.is_some() || training.contact_can_queue() || can_wait || queued;
        let watching = live_view.is_some() && sample.as_ref()
            .and_then(|sample| sample.live.or_else(|| attempt_ordinal(&sample.path))) == live_view;
        let enabled = queued || can_open && !watching;
        if enabled == disabled {
            if enabled {
                commands.entity(entity).remove::<bevy::ui::InteractionDisabled>();
            } else {
                commands.entity(entity).insert(bevy::ui::InteractionDisabled);
            }
        }
        let (style, outline, color) = view::live_button_style(can_open);
        if colors.normal != style.normal {
            *fill = BackgroundColor(style.normal);
            *colors = style;
            *border = outline;
        }
        if let Ok((mut caption, mut ink)) = live_caption.single_mut() {
            let label = if queued {
                "Отменить ожидание"
            } else if watching && live_ordinal.is_some() {
                "Эфир открыт"
            } else if watching {
                "Открыта запись"
            } else if broadcasting.is_some() {
                "Смотреть вживую"
            } else if sample.as_ref().is_some_and(|sample| !sample.follow) {
                "Последний бой"
            } else if training.contact_can_queue() && !training.contact_can_follow() {
                "Смотреть проверку"
            } else if sample.is_some() {
                "Следить за 3D"
            } else if can_wait {
                "Ждать эфир"
            } else if training.selected.status.is_some() || training.watched_attempt_stopped() {
                "Эфир завершён"
            } else {
                "Эфир недоступен"
            };
            caption.set_if_neq(Text::new(label));
            ink.set_if_neq(color);
        }
        let hint = view::live_hint(&training, broadcasting, sample.is_some());
        (!hint.is_empty()).then_some(hint)
    } else {
        None
    };
    let metric = view::card_metric(&training);
    let (state, state_color) = view::status(&training);
    let walking_live = view::walking_live_metric(&training.selected);
    let battle_live = view::battle_live_metric(&training.selected);
    for (_, kind, mut text, mut node, mut ink) in &mut labels {
        let value = match kind {
            view::RunLabel::Status => {
                ink.set_if_neq(TextColor(state_color));
                Some(state)
            }
            view::RunLabel::Progress => progress.as_deref(),
            view::RunLabel::Metric => metric.as_deref(),
            view::RunLabel::Live => live.as_deref(),
            view::RunLabel::WalkingLive => walking_live.as_deref(),
            view::RunLabel::BattleLive => battle_live.as_deref(),
        };
        let display = if value.is_some() { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
        if let Some(value) = value {
            text.set_if_neq(Text::new(value));
        }
    }
    for (bar, mut node) in &mut bars {
        match bar {
            view::ProgressBar::Track => {
                let display = if fraction.is_some() { Display::Flex } else { Display::None };
                if node.display != display {
                    node.display = display;
                }
            }
            view::ProgressBar::Fill => {
                let width = percent(fraction.unwrap_or_default());
                if node.width != width {
                    node.width = width;
                }
            }
        }
    }
}

pub(crate) fn fit_watch_panes(
    lab: Res<Laboratory>,
    window: Query<&Window>,
    scale: Res<UiScale>,
    rail: Query<&ComputedNode, With<ui::WatchDock>>,
    mut drawers: Query<(&view::DrawerHeight, &mut Node)>,
) {
    if !lab.training_open {
        return;
    }
    let available = if lab.training_sample.is_some() {
        window
            .single()
            .ok()
            .zip(rail.single().ok())
            .map(|(window, rail)| {
                let height = (window.height() / scale.0).max(1.);
                let rail_height = rail.size().y * rail.inverse_scale_factor();
                let inset = view::DRAWER_TOP + ui::WATCH_BOTTOM + rail_height + 8.;
                (height - inset).max(0.) * 100. / height
            })
    } else {
        None
    };
    for (height, mut node) in &mut drawers {
        let limit = Val::Vh(available.map_or(height.0, |available| available.min(height.0)));
        if node.max_height != limit {
            node.max_height = limit;
        }
    }
}

pub fn update(
    mut commands: Commands,
    mut lab: ResMut<Laboratory>,
    mut scene: ResMut<Scene>,
    mut training: Option<ResMut<Training>>,
    mut sheet: Query<(&Sheet, &mut Node)>,
    buttons: Query<(&Action, &Interaction), Changed<Interaction>>,
    mut hover: Query<
        (&view::ButtonColors, &Interaction, &mut BackgroundColor),
        Changed<Interaction>,
    >,
    mut lines: Query<(&view::Segment, &ChildOf, &mut UiTransform)>,
    plots: Query<
        (&view::Plot, &Interaction, &bevy::ui::RelativeCursorPosition),
        Changed<Interaction>,
    >,
    sizes: Query<&ComputedNode>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    menu: Option<Res<frontend::Menu>>,
    scrolls: Query<
        (&ScrollPosition, Option<&view::SettingsScroll>, Option<&view::RunsScroll>, Has<view::DetailsScroll>),
        Or<(With<view::SettingsScroll>, With<view::RunsScroll>, With<view::DetailsScroll>)>,
    >,
    mut rendered: Local<RenderedSheet>,
    mut ready_frames: Local<u8>,
) {
    let Some(training) = training.as_deref_mut() else {
        return;
    };
    let Ok((sheet, mut node)) = sheet.single_mut() else {
        return;
    };
    let stopped = training.tick_looplab_stop();
    let mut dirty = training.tick_child() | training.tick_looplab() | stopped;
    let mut detail_input = false;
    let lab_visible = lab.active() && !menu.is_some_and(|menu| menu.shown());
    if !lab_visible {
        training.awaiting_broadcast = false;
        training.cancel_replay_load();
    }
    if !lab_visible || !lab.training_open {
        if lab_visible {
            if training.number_edit.is_some() {
                training.finish_number(false);
            }
            training.poll();
            if lab.training_capture && training.fixture_focus {
                training.capture_comparison_switch(&mut lab);
            }
            training.drive_first_replay(&mut lab, &mut scene);
            training.advance_battle_watch(&mut lab, scene.paused);
        }
        if let Some(follow) = lab.training_battle_follow.take() {
            let (keep, next) = training.battle_follow_step(follow);
            lab.training_battle_follow = keep;
            if let Some(request) = next {
                lab.training_battle = Some(request);
            }
        }
        if node.display != Display::None {
            node.display = Display::None;
        }
        rendered.visible = false;
        return;
    }
    let editing_number = training.number_edit.is_some();
    if keys.just_pressed(KeyCode::Escape) && training.spatial.open {
        keys.reset(KeyCode::Escape);
        training
            .spatial
            .control(spatial::Control::Close, training.repo.as_deref());
        dirty = true;
    }
    if keys.just_pressed(KeyCode::Escape) && training.confirm_stop.is_some() {
        keys.reset(KeyCode::Escape);
        training.confirm_stop = None;
        dirty = true;
    }
    if keys.just_pressed(KeyCode::Escape)
        && training.campaigns_open
    {
        keys.reset(KeyCode::Escape);
        let _ = training.action(Action::Campaigns(false));
        dirty = true;
    }
    if keys.just_pressed(KeyCode::Escape)
        && training.tab == Tab::Comparison
        && training.comparison.source.is_some()
    {
        keys.reset(KeyCode::Escape);
        training.comparison.source = None;
        dirty = true;
    }
    if keys.just_pressed(KeyCode::Escape) && !editing_number {
        let close = if training.settings {
            Some(Action::Settings(false))
        } else if training.history_open {
            Some(Action::History(false))
        } else if training.details_open {
            Some(Action::Details(false))
        } else {
            None
        };
        if let Some(action) = close {
            keys.reset(KeyCode::Escape);
            let _ = training.action(action);
            dirty = true;
        }
    }
    if keys.just_pressed(KeyCode::Escape)
        || buttons.iter().any(|(action, interaction)| {
            matches!(action, Action::Close) && *interaction == Interaction::Pressed
        })
    {
        keys.reset(KeyCode::Escape);
        let _ = training.action(Action::Close);
        lab.training_open = false;
        node.display = Display::None;
        rendered.visible = false;
        return;
    }
    if !training.fixture && lab.training_capture {
        training.fixture = true;
        let path = std::env::var_os("RTS_ML_CAPTURE_RUN").map(PathBuf::from);
        if let Some(path) = path {
            training.reset_view(path);
        }
        training.tab = match std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() {
            Ok("ml-training-battle-watch") if std::env::var_os("RTS_ML_CAPTURE_UNSEEN_3D").is_some() => Tab::Unseen,
            Ok("ml-training-unseen") => Tab::Unseen,
            Ok("ml-training-battle-live" | "ml-training-battle-watch") => Tab::Curves,
            Ok("ml-training-probes") => {
                training.details_open = true;
                Tab::Attempts
            }
            Ok(CAPTURE_LOOPLAB_FOLLOW) => {
                let campaign = training.external_root.as_deref().and_then(|root| {
                    let mut relative = training.selected.path.strip_prefix(root).ok()?.components();
                    match relative.next()? {
                        std::path::Component::Normal(id) => Some(id.to_str()?.to_owned()),
                        _ => None,
                    }
                });
                if let Some(id) = campaign.filter(|_| sample_looplab_node(&training.selected.path).is_some()) {
                    training.watch_campaign = Some(id.clone());
                    training.campaign_id = Some(id);
                    training.auto_watch = true;
                } else {
                    eprintln!("TRAINING_CAPTURE_FOLLOW_ERROR an external LoopLab node is required");
                    lab.training_capture_ready = true;
                }
                Tab::Curves
            }
            Ok("ml-training-looplab" | "ml-training-looplab-replay") => {
                training.campaigns_open = true;
                training.campaign_id = std::env::var("RTS_ML_CAPTURE_CAMPAIGN").ok();
                if std::env::var_os("RTS_ML_CAPTURE_CAMPAIGN_TAB").is_some() {
                    training.watch_campaign = training.campaign_id.clone();
                    training.campaigns_open = false;
                    training.details_open = true;
                    Tab::Campaign
                } else {
                    Tab::Curves
                }
            }
            Ok("ml-training-settings") => {
                if let Some(index) = std::env::var("RTS_ML_CAPTURE_TRAINER")
                    .ok()
                    .and_then(|id| training.trainers.iter().position(|trainer| trainer.id == id))
                {
                    training.trainer = index;
                }
                training.settings = true;
                training.walking_reinforcement = std::env::var_os("RTS_ML_CAPTURE_WALKING_RL").is_some();
                training.battle_reinforcement = std::env::var_os("RTS_ML_CAPTURE_BATTLE_RL").is_some();
                training.launch_parameters = !training.reinforcement()
                    && std::env::var_os("RTS_ML_CAPTURE_LAUNCH_ONLY").is_none();
                Tab::Curves
            }
            Ok("ml-training-spatial") => {
                if let Some(course) = std::env::var("RTS_ML_CAPTURE_SPATIAL_COURSE")
                    .ok()
                    .and_then(|value| value.parse::<usize>().ok())
                    .filter(|&index| index < spatial::SCENARIOS.len())
                {
                    training.spatial.course = course;
                }
                if std::env::var_os("RTS_ML_CAPTURE_SPATIAL_OVERLAY").is_some() {
                    training.spatial.overlay = true;
                    training.spatial.layers[4] = true;
                }
                training.spatial.focus_foot = std::env::var("RTS_ML_CAPTURE_SPATIAL_FOOT")
                    .ok()
                    .and_then(|value| value.parse::<usize>().ok());
                training.spatial.close_up = training.spatial.focus_foot.is_some()
                    && std::env::var_os("RTS_ML_CAPTURE_SPATIAL_CLOSEUP").is_some();
                training.spatial.history =
                    std::env::var_os("RTS_ML_CAPTURE_SPATIAL_HISTORY").is_some();
                Tab::Curves
            }
            Ok("ml-training-population") => Tab::Population,
            Ok("ml-training-matches") => Tab::Matches,
            Ok("ml-training-reports") => Tab::Reports,
            Ok("ml-training-courses") => {
                training.course = std::env::var("RTS_ML_CAPTURE_COURSE")
                    .ok().and_then(|value| value.parse().ok());
                Tab::Courses
            }
            Ok("ml-training-compare") => {
                if let Some(path) = std::env::var_os("RTS_ML_CAPTURE_COMPARE").map(PathBuf::from) {
                    training.pin(path);
                }
                Tab::Comparison
            }
            _ => Tab::Curves,
        };
    }
    for (action, interaction) in &buttons {
        if *interaction == Interaction::Pressed {
            let details_were_open = training.details_visible();
            if let Err(error) = training.action(*action) {
                if training
                    .number_error
                    .as_ref()
                    .is_none_or(|(_, field_error)| *field_error != error)
                {
                    training.notice = error;
                }
                dirty |= !matches!(action, Action::EditNumber(_));
            } else if matches!(action, Action::Recordings | Action::Tab(_) | Action::Stage(_) | Action::Metric(_)
                | Action::Course(_) | Action::CourseRecordings(_) | Action::CoursePoint(_)
                | Action::FollowPlot | Action::StepPlot(_) | Action::PlotPoint(..) | Action::ShowChart
                | Action::InspectGeneration(..) | Action::Generation(_) | Action::Latest
                | Action::Page(_) | Action::Candidate(_) | Action::BackToCandidates
                | Action::CandidateRecordings(_) | Action::CandidateRecordingPage(_)
                | Action::AllMatches | Action::Opponent(_) | Action::MatchDetail(_))
            {
                detail_input = true;
                dirty |= !details_were_open && matches!(action, Action::Tab(Tab::Campaign));
            } else {
                dirty |= !matches!(action, Action::EditNumber(_) | Action::BattleLive);
            }
        }
    }
    let run_list = training.run_list_revision;
    let campaign_detail = training.campaign_detail_revision;
    let recent_recordings = (training.selected.artifacts.len(), training.selected.attempt_floor);
    let data_changed = training.poll();
    if lab.training_capture && training.fixture_focus {
        dirty |= training.capture_comparison_switch(&mut lab);
    }
    dirty |= training.drive_first_replay(&mut lab, &mut scene);
    if !lab.training_open {
        node.display = Display::None;
        rendered.visible = false;
        return;
    }
    dirty |= lab.training_watch.command == Some(WatchAction::Metrics);
    training.advance_battle_watch(&mut lab, scene.paused);
    if !lab.training_open {
        node.display = Display::None;
        rendered.visible = false;
        return;
    }
    if let Some(request) = training.pending_battle.take() {
        lab.training_battle = Some(request);
        lab.training_open = false;
        return;
    }
    if training.spatial.open {
        for (key, control) in [
            (KeyCode::Space, spatial::Control::Play),
            (KeyCode::ArrowLeft, spatial::Control::Step(-1)),
            (KeyCode::ArrowRight, spatial::Control::Step(1)),
        ] {
            if keys.just_pressed(key) {
                keys.reset(key);
                training.spatial.control(control, training.repo.as_deref());
            }
        }
    } else if !editing_number
        && training.tab == Tab::Curves
        && !training.settings
        && !training.campaigns_open
    {
        for (key, direction) in [(KeyCode::ArrowLeft, -1), (KeyCode::ArrowRight, 1)] {
            if keys.just_pressed(key) {
                keys.reset(key);
                if view::adjacent_plot_step(training, direction).is_some() {
                    let _ = training.action(Action::StepPlot(direction));
                    detail_input = true;
                }
            }
        }
    }
    for (plot, interaction, cursor) in &plots {
        if *interaction == Interaction::Pressed && cursor.cursor_over() {
            if let Some(step) = cursor
                .normalized
                .and_then(|point| plot.nearest(point.x + 0.5))
            {
                match plot.target {
                    view::PlotTarget::Stage(stage) => {
                        training.stage = Some(stage);
                        training.chart_step = Some(step);
                    }
                    view::PlotTarget::Course(course) => {
                        training.course = Some(course);
                        training.course_point = Some(step);
                    }
                }
                detail_input = true;
            }
        }
    }
    for (colors, interaction, mut background) in &mut hover {
        background.0 = if *interaction == Interaction::None {
            colors.normal
        } else {
            colors.highlight
        };
    }
    for (line, parent, mut transform) in &mut lines {
        if let Ok(size) = sizes.get(parent.parent()) {
            let delta = line.delta * size.size() * size.inverse_scale_factor() * 0.01;
            transform.set_if_neq(UiTransform {
                scale: Vec2::new(delta.length(), 1.),
                rotation: Rot2::radians(delta.y.atan2(delta.x)),
                ..default()
            });
        }
    }
    let fixture_stop = training.fixture
        && std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok(CAPTURE_LOOPLAB_STOP);
    if training.fixture && !training.fixture_focus {
        if std::env::var_os("RTS_ML_CAPTURE_CURVES").is_some() {
            if training.selected.caught_up && !training.selected.stages.is_empty() {
                if let Ok(requested) = std::env::var("RTS_ML_CAPTURE_STAGE") {
                    let Some(index) = training.selected.stages.iter().position(|stage| stage.id == requested) else {
                        return;
                    };
                    let _ = training.action(Action::Stage(index));
                }
                training.details_open = true;
                training.fixture_focus = true;
                if let Some(step) = std::env::var("RTS_ML_CAPTURE_PLOT_POINT")
                    .ok().and_then(|value| value.parse::<u32>().ok())
                {
                    let play = std::env::var_os("RTS_ML_CAPTURE_PLOT_RECORDING").is_some();
                    match view::capture_plot_point(training, step, play).map(|action| training.action(action)) {
                        Some(Ok(())) => println!("TRAINING_PLOT_CAPTURE step={step} play={play}"),
                        _ => {
                            eprintln!("TRAINING_PLOT_CAPTURE_ERROR step={step} play={play}");
                            lab.training_capture_ready = true;
                        }
                    }
                }
                dirty = true;
            }
        } else if training.reinforcement() && std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("ml-training-settings")
            && (std::env::var_os("RTS_ML_CAPTURE_WALKING_RL_START").is_some()
                || std::env::var_os("RTS_ML_CAPTURE_BATTLE_RL_START").is_some())
        {
            training.fixture_focus = true;
            if let Err(error) = training.action(Action::Start) {
                eprintln!("TRAINING_CAPTURE_LAUNCH_ERROR {error}");
                training.notice = error;
                lab.training_capture_ready = true;
            } else {
                training.auto_watch = true;
            }
            dirty = true;
        } else if fixture_stop || std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok(CAPTURE_LOOPLAB_LIVE) {
            training.fixture_focus = true;
            if let Some(battle) = training.trainers.iter().position(|trainer| trainer.id == "battle") {
                training.trainer = battle;
            }
            training.options.extend([
                ("policy_version".into(), data::Value::Integer(18)),
                (
                    "start_ron".into(),
                    data::Value::Text("data/battle-ai-ml.ron".into()),
                ),
                ("arena_seed".into(), data::Value::Integer(20264903)),
                ("arena_family".into(), data::Value::Text("open".into())),
                ("evolve".into(), data::Value::Text("tactics".into())),
            ]);
            if fixture_stop {
                training.budget[1] = Some(4);
                training.budget[2] = Some(12);
            }
            if let Err(error) = training.action(Action::LoopLab) {
                eprintln!("TRAINING_CAPTURE_LAUNCH_ERROR {error}");
                training.notice = error;
                lab.training_capture_ready = true;
            } else {
                training.auto_watch = !fixture_stop;
            }
            dirty = true;
        } else if training.campaigns_open || training.tab == Tab::Campaign {
            let capture_page = std::env::var("RTS_ML_CAPTURE_REPLAY_PAGE")
                .ok()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1)
                .saturating_sub(1);
            if let Some(details) = training.visible_replay_page() {
                if details.replay_page < capture_page && details.more_replays {
                    let _ = training.action(Action::CampaignReplayPage(1));
                    dirty = true;
                } else if std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() != Ok("ml-training-looplab-replay") {
                    training.fixture_focus = true;
                } else if training.action(Action::CampaignReplay(0)).is_ok() {
                    training.fixture_focus = true;
                    return;
                }
            }
        } else if training.tab == Tab::Courses && std::env::var_os("RTS_ML_CAPTURE_COURSE_CHECK").is_some() {
            let Some((index, _)) = training.course.and_then(|course| training.course_check(course, "candidate")) else { return };
            if training.action(Action::BattleSample(index)).is_ok() {
                training.fixture_focus = true;
            }
        } else if std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("ml-training-battle-watch") {
            let league = std::env::var_os("RTS_ML_CAPTURE_WATCH_LEAGUE").is_some();
            let action = if let Ok(side) = std::env::var("RTS_ML_CAPTURE_UNSEEN_3D") {
                let arena = std::env::var("RTS_ML_CAPTURE_UNSEEN_ARENA").ok();
                let Some(index) = training.battle_samples(false).find(|&index| {
                    let artifact = &training.selected.artifacts[index];
                    artifact.2 == "seeded_verify" && training.selected.attempts.get(&artifact.0)
                        .is_some_and(|attempt| attempt.candidate.as_deref() == Some("candidate")
                            && attempt.side.as_deref() == Some(side.as_str())
                            && attempt.arena.as_deref().is_some_and(|name| arena.as_deref()
                                .map_or_else(|| name.starts_with("approach_"), |arena| name == arena)))
                }) else { return };
                Action::BattleSample(index)
            } else if std::env::var_os("RTS_ML_CAPTURE_WATCH_LIVE").is_some() {
                Action::BattleLive
            } else {
                let probe = std::env::var_os("RTS_ML_CAPTURE_UNSEEN_SWITCH_TICK")
                    .and_then(|_| training.battle_samples(false).find(|&index| {
                        training.probe_metadata(index)
                            .is_some_and(|metadata| metadata.candidate.as_deref() == Some("probe"))
                    }));
                probe.map_or(Action::BattleWatch(league), Action::BattleSample)
            };
            if training.action(action).is_ok() {
                if training.waiting_for_live() {
                    println!("TRAINING_WATCH_QUEUED stage={}", training.selected.active_stage);
                }
                training.fixture_focus = true;
                return;
            }
        } else if std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("ml-training-battle-live") {
            if training.selected.caught_up && training.battle_checkpoint(None).is_some() {
                training.action(Action::BattleOpen(None)).unwrap();
                lab.training_battle = training.pending_battle.take();
                lab.training_open = false;
                training.fixture_focus = true;
            }
        } else if std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("ml-training-spatial") {
            if training.selected.path.as_os_str().is_empty() || training.selected.caught_up {
                let _ = training.open_spatial(None);
                training.fixture_focus = true;
                dirty = true;
            }
        } else if training.tab == Tab::Comparison
            && std::env::var_os("RTS_ML_CAPTURE_COMPARE_DETAIL").is_some()
        {
            if training.selected.status.is_some()
                && training
                    .pinned
                    .as_ref()
                    .is_some_and(|run| run.status.is_some())
                && training
                    .paired_cases()
                    .is_some_and(|cases| !cases.is_empty())
            {
                if std::env::var_os("RTS_ML_CAPTURE_COMPARE_INCOMPLETE").is_some() {
                    let _ = training.action(Action::CompareIncomplete(true));
                }
                let _ = training.action(Action::CompareCase(0));
                if let Some(column) = std::env::var("RTS_ML_CAPTURE_COMPARE_MATCH")
                    .ok()
                    .and_then(|value| value.parse::<usize>().ok())
                {
                    let _ = training.action(Action::CompareMatch(0, column));
                }
                training.fixture_focus = true;
                dirty = true;
            }
        } else if let Ok(value) = std::env::var("RTS_ML_CAPTURE_GENERATION") {
            if let Ok(step) = value.parse::<u32>() {
                let stage = std::env::var("RTS_ML_CAPTURE_GENERATION_STAGE").unwrap_or_else(|_| "league".into());
                let key = (stage, step);
                if training
                    .selected
                    .generations
                    .get(&key)
                    .is_some_and(|generation| !generation.candidates.is_empty())
                {
                    training.fixture_focus = true;
                    training.generation = Some(key);
                    if training.tab == Tab::Population {
                        if let Some(index) = std::env::var("RTS_ML_CAPTURE_CANDIDATE_RECORDINGS")
                            .ok().and_then(|value| value.parse::<usize>().ok())
                        {
                            let _ = training.action(Action::CandidateRecordings(index));
                        }
                    }
                    if training.tab == Tab::Matches
                        && std::env::var_os("RTS_ML_CAPTURE_FIRST_CANDIDATE").is_some()
                    {
                        training.tab = Tab::Population;
                        let _ = training.action(Action::Candidate(0));
                        if std::env::var_os("RTS_ML_CAPTURE_MATCH_DETAIL").is_some() {
                            let selection =
                                view::generation(training).and_then(|(_, generation)| {
                                    generation
                                        .matches
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, record)| {
                                            training.candidate.as_ref() == Some(&record.id)
                                        })
                                        .enumerate()
                                        .filter(|(_, (_, record))| record.details.is_some())
                                        .max_by(|(_, (_, a)), (_, (_, b))| {
                                            a.score.abs().total_cmp(&b.score.abs())
                                        })
                                        .map(|(row, (index, _))| {
                                            (row / view::match_rows(false, generation), index)
                                        })
                                });
                            if let Some((page, index)) = selection {
                                training.page = page;
                                let _ = training.action(Action::MatchDetail(index));
                            }
                        }
                    }
                    dirty = true;
                }
            }
        } else {
            training.fixture_focus = true;
        }
    }
    if fixture_stop && training.fixture_focus && !training.fixture_stop_requested
        && training.active_stage().is_some()
        && matches!(training.stop_target(), Some(StopTarget::LoopLab { .. }))
    {
        if training.confirm_stop.is_some() {
            training.fixture_stop_requested = true;
            if let Err(error) = training.action(Action::Stop) {
                eprintln!("TRAINING_CAPTURE_STOP_ERROR {error}");
                lab.training_capture_ready = true;
            }
        } else {
            let _ = training.action(Action::ConfirmStop(true));
        }
        dirty = true;
    }
    if fixture_stop && training.fixture_stop_requested && stopped {
        eprintln!("TRAINING_CAPTURE_STOP_RESULT {}", training.notice);
        lab.training_capture_ready = true;
    }
    if training.spatial.poll() {
        if lab.training_capture {
            if let Some(tick) = std::env::var("RTS_ML_CAPTURE_SPATIAL_TICK")
                .ok()
                .and_then(|value| value.parse::<u32>().ok())
            {
                training.spatial.seek(tick);
            }
            if std::env::var_os("RTS_ML_CAPTURE_SPATIAL_PLAY").is_some() {
                training.spatial.control(spatial::Control::Play, None);
            }
        }
        dirty = true;
    }
    let full = !rendered.visible || dirty;
    let card = (full || data_changed).then(|| training.summary_signature());
    let card_changed = card.as_ref().is_some_and(|card| rendered.card.as_ref() != Some(card));
    let runs_changed = training.runs_visible() && run_list != training.run_list_revision;
    let draw_main = full || !training.spatial.open && (card_changed || runs_changed);
    let draw_detail = full || !training.spatial.open && (
        (data_changed || detail_input) && training.details_visible()
            || training.runs_visible() && (runs_changed || campaign_detail != training.campaign_detail_revision
                || recent_recordings != (training.selected.artifacts.len(), training.selected.attempt_floor))
    );
    let draw_spatial = full || data_changed && training.spatial.open;
    if draw_main || draw_detail || draw_spatial {
        *ready_frames = 0;
        rendered.visible = true;
        if node.display != Display::Flex {
            node.display = Display::Flex;
        }
    }
    if draw_main {
        rendered.card = card;
        let mut dock = commands.entity(sheet.main);
        dock.despawn_related::<Children>();
        if !training.spatial.open {
            let scroll = scrolls.iter()
                .find(|(_, settings, runs, _)| {
                    if training.runs_visible() {
                        runs.is_some_and(|runs| runs.0 == training.run_filter)
                    } else {
                        settings.is_some_and(|settings| settings.0 == training.trainer)
                    }
                })
                .map_or(0., |(position, _, _, _)| position.y);
            dock.with_children(|parent| view::draw_main(parent, training, scroll));
        }
    }
    if draw_detail {
        let refreshed = !training.spatial.open && rendered.detail.as_mut()
            .is_some_and(|pane| pane.refresh(&mut commands, training));
        if !refreshed {
            rendered.detail = None;
            let mut dock = commands.entity(sheet.detail);
            dock.despawn_related::<Children>();
            if !training.spatial.open {
                let scroll = if full { 0. } else {
                    scrolls.iter().find(|(_, _, _, detail)| *detail).map_or(0., |(position, _, _, _)| position.y)
                };
                dock.with_children(|parent| {
                    rendered.detail = view::draw_details(parent, training, scroll);
                });
            }
        }
    }
    if draw_spatial {
        let mut dock = commands.entity(sheet.spatial);
        dock.despawn_related::<Children>();
        if training.spatial.open {
            dock.with_children(|parent| view::motion_view(parent, training, false));
        }
    }
    if training.spatial.open && training.spatial.running {
        *ready_frames = 0;
    } else {
        *ready_frames = ready_frames.saturating_add(1);
    }
    if lab.training_capture && !lab.training_capture_ready && *ready_frames >= 3
        && std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok(CAPTURE_LOOPLAB_FOLLOW)
    {
        let score = training.external_scoring();
        let ready = match std::env::var("RTS_ML_CAPTURE_SCORE").as_deref() {
            Ok("active") => matches!(score, Some(campaign::Scoring::Checking(Some(pairs)))
                if pairs.done > 0 && pairs.done < pairs.total),
            Ok("complete") => matches!(score, Some(campaign::Scoring::Evaluated(Some(_)))),
            _ => false,
        };
        if ready {
            println!("TRAINING_SCORE_CAPTURE {score:?}");
            lab.training_capture_ready = true;
        }
    }
    if lab.training_capture
        && std::env::var_os("RTS_ML_CAPTURE_WATCH_TICK").is_none()
        && std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() != Ok(CAPTURE_LOOPLAB_LIVE)
        && std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() != Ok(CAPTURE_LOOPLAB_FOLLOW)
        && !fixture_stop
        && training.fixture_focus
        && training.replay_load.is_none()
        && (!training.spatial.open || !training.spatial.running)
        && (training.tab != Tab::Comparison
            || training
                .paired_cases()
                .is_some_and(|cases| !cases.is_empty()))
        && *ready_frames >= (if training.spatial.open { 24 } else { 3 })
        && (std::env::var_os("RTS_ML_CAPTURE_RUN").is_none()
            || !training.selected.stages.is_empty())
    {
        lab.training_capture_ready = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tactic_probe_matches_only_the_other_role_for_the_same_arena_side_and_tick() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("tactic-probe-test".into());
        training.selected.manifest = Some(serde_json::from_str(
            r#"{"schema":1,"trainer":"battle","profile":"tactic-probes","started_at":"","seed":1,"threads":1,"python":"test"}"#,
        ).unwrap());
        let sha = "a".repeat(64);
        for (tape, role, side, tick) in [
            ("probe.rtsr", "probe", "Enemy", 160),
            ("rules.rtsr", "rules", "Enemy", 160),
            ("other-side.rtsr", "rules", "Allied", 160),
            ("other-tick.rtsr", "rules", "Enemy", 0),
        ] {
            training.selected.add(serde_json::from_value(serde_json::json!({
                "type":"attempt","tape":tape,"label":"Сближение","stage":"prepare","generation":1,
                "kind":"battle-attempt","sha256":sha,"arena":"spider-1","candidate":role,
                "side":side,"tactic_probe_tick":tick
            })).unwrap());
        }
        let probe = training.battle_sample(0, false).unwrap();
        let rules = training.battle_sample(1, false).unwrap();
        assert_eq!(probe.probe.as_ref().map(|probe| probe.tick), Some(160));
        assert!(rules.rules_control && !rules.verification);
        assert_eq!(training.probe_counterpart(&probe), Some(1));
        assert_eq!(training.probe_counterpart(&rules), Some(0));
        training.selected.add(serde_json::from_value(serde_json::json!({
            "type":"attempt","tape":"duplicate.rtsr","label":"Сближение","stage":"prepare","generation":1,
            "kind":"battle-attempt","sha256":sha,"arena":"spider-1","candidate":"rules",
            "side":"Enemy","tactic_probe_tick":160
        })).unwrap());
        assert_eq!(training.probe_counterpart(&probe), None);
    }

    #[test]
    fn decision_navigation_lands_after_applied_commands_and_tactic_switches() {
        use modding::{battle_ai_ml::Tuning, explosion::ExplosionConfig};
        use sim_core::{
            blast::battle::{commands::{Command, CommandPhase, Outcome, Producer, Record}, Order},
            range_replay::{Tactics, Tape},
        };
        use std::sync::Arc;

        let mut training = Training::new(TextFont::default());
        training.reset_view("decisions".into());
        training.selected.manifest = Some(serde_json::from_str(
            r#"{"schema":1,"trainer":"walking","profile":"quick","started_at":"","seed":1,"threads":2,"python":"test"}"#,
        ).unwrap());
        training.selected.add(serde_json::from_str(
            r#"{"type":"attempt","tape":"walk.rtsr","label":"Овраг","stage":"rl_walk","generation":1,"kind":"walking-attempt","sha256":"old"}"#,
        ).unwrap());
        let command = |tick, outcome| Record {
            requested_tick: tick,
            assigned_tick: tick,
            phase: CommandPhase::BetweenTicks,
            producer: Producer::Player,
            sequence: 0,
            command: Command::Order { actor: 0, order: Order::Move, destination: Some([1, 2]) },
            outcome,
        };
        let mut lab = Laboratory::new(false);
        lab.training_sample = training.battle_sample(0, false);
        lab.training_watch.has_supports = true;
        lab.training_watch.show_supports = true;
        lab.replay.tape = Some(Arc::new(Tape {
            snapshot: Vec::new(),
            config: ExplosionConfig::from_ron(include_str!("../../../../../../data/explosion.ron")).unwrap(),
            start: 40, end: 90, end_hash: 0,
            records: vec![command(40, Outcome::Applied), command(43, Outcome::Rejected),
                          command(65, Outcome::Queued), command(90, Outcome::Applied)],
            tactics: None,
        }));
        lab.replay.position = Some(40);
        lab.training_watch.walking_decisions = vec![(0, data::WalkingReason::Starting)];
        assert!(super::super::ui::watch_text(&lab, 60).is_empty());
        assert_eq!(support_frame_target(&lab, false), None);
        assert_eq!(support_frame_target(&lab, true), Some(41));
        assert!(decision_controls(&lab));
        assert_eq!(decision_target(&lab, false), None);
        assert_eq!(decision_target(&lab, true), Some(41));
        lab.replay.position = Some(41);
        assert_eq!(super::super::ui::watch_text(&lab, 60),
            "Команда шагоходу · Идти к точке [1, 2] · кадр 1 · Первые шаги по маршруту");
        assert!(!super::super::ui::watch_text(&lab, 47).contains("Идти к точке"));
        assert_eq!(support_frame_target(&lab, false), Some(40));
        assert_eq!(decision_target(&lab, true), Some(66));
        lab.replay.position = Some(66);
        assert_eq!(decision_target(&lab, false), Some(41));
        assert_eq!(decision_target(&lab, true), None);

        let packs = vec![Arc::new(Tuning::disabled_zero()), Arc::new(Tuning::stock())];
        let mut tactics = Tactics::new(packs, [0, 0]).unwrap();
        assert!(tactics.update_live(&[[54, 1, 0], [65, 1, 1]], 40, 40, 90));
        let tape = Arc::get_mut(lab.replay.tape.as_mut().unwrap()).unwrap();
        tape.tactics = Some(tactics);
        lab.training_sample.as_mut().unwrap().walking = false;
        assert!(super::super::ui::watch_text(&lab, 60).is_empty());
        lab.training_watch.show_decisions = true;
        lab.replay.position = Some(54);
        assert_eq!(decision_target(&lab, true), Some(55));
        assert_eq!(decision_target(&lab, false), Some(40));
        lab.replay.position = Some(55);
        assert_eq!(decision_target(&lab, true), Some(66));
        assert_eq!(decision_target(&lab, false), Some(40));
        lab.replay.position = Some(66);
        assert_eq!(decision_target(&lab, false), Some(55));
        assert_eq!(decision_target(&lab, true), None);
        // PPO can select the same tactic twice without adding a switch to the tape.
        let sample = lab.training_sample.as_mut().unwrap();
        sample.candidate_side = Some(0);
        sample.tactical_decisions = vec![
            (40, 0, Some(6400)), (54, 1, Some(3600)), (60, 1, Some(4100)), (65, 1, Some(5100)),
        ];
        assert_eq!(decision_target(&lab, false), Some(61));
        lab.replay.position = Some(55);
        assert_eq!(decision_target(&lab, true), Some(61));
        let choices = battle_review::tactic_choices(&lab).unwrap();
        assert_eq!(choices.current_slot(), Some(1));
        assert_eq!(choices.title(false), "Решения PPO · всего 4");
        assert_eq!(choices.label(2).as_deref(), Some("№3 · тик 21"));
        assert_eq!(tactic_choice_target(&lab, 2), Some(61));
        assert_eq!(tactic_choice_target(&lab, 4), None);

        lab.training_sample.as_mut().unwrap().tactical_decisions = (40..53)
            .map(|tick| (tick, 0, Some(6400))).chain([(90, 0, Some(6400))]).collect();
        lab.replay.position = Some(47);
        assert_eq!(battle_review::tactic_choices(&lab).unwrap().current_slot(), Some(6));
        lab.replay.position = Some(48);
        let choices = battle_review::tactic_choices(&lab).unwrap();
        assert_eq!(choices.current_slot(), Some(0));
        assert_eq!(choices.label(0).as_deref(), Some("№8 · тик 8"));
        assert_eq!(tactic_choice_target(&lab, 0), Some(48));
        assert_eq!(tactic_choice_target(&lab, 5), Some(53));
        assert_eq!(tactic_choice_target(&lab, 6), None);
        lab.replay.target = Some(49);
        assert_eq!(tactic_choice_target(&lab, 0), None);
        lab.replay.target = None;
        lab.replay.begin_live();
        assert!(!decision_controls(&lab));
        assert_eq!(decision_target(&lab, false), None);
        assert_eq!(battle_review::tactic_choices(&lab).unwrap().label(0).as_deref(), Some("№8 · тик 8"));
        assert_eq!(tactic_choice_target(&lab, 0), None);
        assert_eq!(support_frame_target(&lab, false), None);
    }

    #[test]
    fn live_ppo_choices_cannot_be_rewritten_or_move_ahead_of_simulation() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("live-ppo-test".into());
        for (tick, choices) in [
            (24, vec![(0, 0, 5622)]),
            (80, vec![(0, 0, 5622), (80, 1, 4378)]),
            (104, vec![(0, 0, 5622), (80, 1, 4378)]),
            (128, vec![(0, 0, 9000), (80, 1, 1000)]),
        ] {
            training.selected.add(serde_json::from_value(serde_json::json!({
                "type":"live_battle","ordinal":1,"label":"Танки","stage":"rl_battle",
                "side":"Allied","tick":tick,"tactical_decisions":choices
            })).unwrap());
            let live = training.selected.live_attempts.get(&1).unwrap();
            assert_eq!(live.tick, tick);
            let expected = if tick < 104 { &[(0, 0, Some(5622))][..] }
                else { &[(0, 0, Some(5622)), (80, 1, Some(4378))][..] };
            assert_eq!(live.tactical_decisions, expected);
        }
        assert_eq!(training.live_sample(1, false).unwrap().tactical_decisions,
                   [(0, 0, Some(5622)), (80, 1, Some(4378))]);
    }

    #[test]
    fn paired_battle_verification_keeps_its_live_roles_and_greedy_decisions() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("battle-check-live".into());
        let add = |t: &mut Training, event| t.selected.add(serde_json::from_str(event).unwrap());
        add(&mut training,
            r#"{"type":"stage","stage":"seeded_verify","label":"Проверка","total":2,"preview":"live","continuous_live":true}"#);
        add(&mut training,
            r#"{"type":"live_battle","stage":"seeded_verify","ordinal":7,"step":1,"label":"Обычные правила","side":"Allied","candidate":"rules","tick":48,"battle_progress":{"alive":[10,10],"armed":[10,10],"damage":[0,0]},"tactic_switches":[],"tactical_decisions":[[0,0,null]]}"#);
        let rules = training.live_entry().unwrap();
        assert!(rules.rules_control && rules.verification && rules.reinforcement);
        assert!(rules.tactical_decisions.is_empty());
        assert!(view::battle_live_metric(&training.selected).unwrap().contains("Проверочная пара 1"));
        add(&mut training,
            r#"{"type":"live_battle","stage":"seeded_verify","ordinal":8,"step":1,"label":"Модель","side":"Allied","candidate":"candidate","tick":104,"tactic_switches":[[80,1,0]],"tactical_decisions":[[0,0,null],[80,1,null]]}"#);
        add(&mut training,
            r#"{"type":"live_battle","stage":"seeded_verify","ordinal":8,"step":1,"label":"Модель","side":"Allied","candidate":"candidate","tick":128,"tactic_switches":[[80,1,0]],"tactical_decisions":[[0,0,5000],[80,1,5000]]}"#);
        add(&mut training,
            r#"{"type":"live_battle","stage":"rl_battle","ordinal":9,"label":"Запоздавшее обучение","tick":160}"#);
        let model = training.live_entry().unwrap();
        assert!(!model.rules_control && model.verification);
        assert_eq!(model.context, "Проверка на новых аренах · пара 1");
        assert_eq!(model.tactical_decisions, [(0, 0, None), (80, 1, None)]);
        assert_eq!(training.selected.live_attempts[&8].tactic_switches.as_deref(), Some(&[[80, 1, 0]][..]));
        assert_eq!(view::evaluation_progress(&training.selected).as_deref(), Some("Пар боёв 0 из 2"));
        assert!(view::card_metric(&training).unwrap().contains("первой пары"));
        add(&mut training,
            r#"{"type":"metric","stage":"seeded_verify","step":1,"values":{"holdout_win_rate":1,"baseline_win_rate":0.5}}"#);
        assert_eq!(view::card_metric(&training).as_deref(), Some("Матчевые очки · модель 100.0% · правила 50.0%"));
        assert_eq!(view::evaluation_progress(&training.selected).as_deref(), Some("Пар боёв 1 из 2"));
        assert_eq!(view::metric_names(&training.selected.stages[0]), ["holdout_win_rate"]);
    }

    #[test]
    fn warmup_probes_keep_the_broadcast_and_archived_pair_distinct_from_learning() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("battle-probes".into());
        let add = |t: &mut Training, event| t.selected.add(serde_json::from_str(event).unwrap());
        add(&mut training,
            r#"{"type":"stage","stage":"battle_probes","label":"Пробные бои","total":12,"preview":"live","continuous_live":true}"#);
        add(&mut training,
            r#"{"type":"live_battle","stage":"battle_probes","ordinal":1,"step":1,"label":"Правила","side":"Allied","candidate":"rules","tick":48,"tactic_switches":[],"battle_progress":{"alive":[10,10],"armed":[10,10],"damage":[0,0]}}"#);
        assert!(training.live_entry().unwrap().rules_control);
        add(&mut training,
            r#"{"type":"live_battle","stage":"battle_probes","ordinal":2,"step":1,"label":"Пробуем тактику","side":"Allied","candidate":"probe","tick":104,"tactic_switches":[[80,0,0]],"tactical_decisions":[[0,1,null]],"battle_progress":{"alive":[9,10],"armed":[9,10],"damage":[0.1,0]}}"#);
        let probe = training.live_entry().unwrap();
        assert_eq!(probe.team_role, Some("пробная тактика"));
        assert!(probe.reinforcement);
        assert!(probe.tactical_decisions.is_empty());
        assert_eq!(training.selected.live_attempts[&2].tactic_switches.as_deref(), Some(&[[80, 0, 0]][..]));
        assert!(view::battle_live_metric(&training.selected).unwrap().contains("Пробуем тактику"));
        for (role, ordinal) in [("rules", 1), ("probe", 2)] {
            training.selected.add(serde_json::from_value(serde_json::json!({
                "type":"attempt","tape":format!("attempt-{ordinal:08}.rtsr"),"label":role,
                "stage":"battle_probes","generation":1,"kind":"battle-attempt","ordinal":ordinal,
                "arena":"tanks10","side":"Allied","candidate":role,"tactic_probe_tick":0,
                "sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            })).unwrap());
        }
        let selected = training.battle_sample(1, false).unwrap();
        assert_eq!(training.probe_counterpart(&selected), Some(0));
        add(&mut training,
            r#"{"type":"metric","stage":"battle_probes","step":1,"values":{"tactic_comparisons":4,"decision_samples":2}}"#);
        assert_eq!(view::evaluation_progress(&training.selected).as_deref(), Some("Арен проверено 1 из 12"));
        assert_eq!(view::card_metric(&training).as_deref(), Some("Сравнений 4 · примеров для обучения 2"));
        add(&mut training, r#"{"type":"stage","stage":"battle_warmup","label":"Начальное обучение","total":1}"#);
        assert!(training.live_entry().is_none());
    }

    #[test]
    fn drawers_keep_the_measured_attempt_rail_clear() {
        let mut app = App::new();
        let mut lab = Laboratory::new(false);
        lab.training_open = true;
        lab.training_sample = Some(BattleSample {
            run: PathBuf::from("fixture"),
            attempt: None,
            index: 0,
            path: PathBuf::from("fixture.rtsr"),
            sha256: None,
            live: None,
            walking: false,
            reinforcement: false,
            walking_goal: None,
            candidate_side: None,
            team_role: None,
            rules_control: false,
            probe: None,
            opening_choice: None,
            tactical_decisions: Vec::new(),
            tactic_titles: Vec::new(),
            label: String::new(),
            context: String::new(),
            league: false,
            verification: false,
            follow: false,
            campaign: None,
        });
        let scale = 1.25;
        app.insert_resource(lab)
            .insert_resource(UiScale(scale))
            .add_systems(Update, fit_watch_panes);
        let world = app.world_mut();
        world.spawn(Window {
            resolution: bevy::window::WindowResolution::new(960, 540),
            ..default()
        });
        let rail = world.spawn((
            ui::WatchDock,
            ComputedNode {
                size: Vec2::new(920., 110. * scale),
                inverse_scale_factor: 1. / scale,
                ..default()
            },
        )).id();
        let left = world.spawn((view::DrawerHeight(85.), Node::default())).id();
        let right = world.spawn((view::DrawerHeight(71.), Node::default())).id();

        for rail_height in [110., 144.] {
            app.world_mut().get_mut::<ComputedNode>(rail).unwrap().size.y = rail_height * scale;
            app.update();
            let logical_height = 540. / scale;
            let available = (logical_height - (16. + 10. + rail_height + 8.)) * 100. / logical_height;
            for drawer in [left, right] {
                assert_eq!(app.world().get::<Node>(drawer).unwrap().max_height, Val::Vh(available));
            }
        }

        app.world_mut().resource_mut::<Laboratory>().training_sample = None;
        app.update();
        assert_eq!(app.world().get::<Node>(left).unwrap().max_height, Val::Vh(85.));
        assert_eq!(app.world().get::<Node>(right).unwrap().max_height, Val::Vh(71.));
    }

    #[test]
    fn looplab_pair_count_refreshes_with_the_same_card_and_training_cursor() {
        use super::super::integration_tests::{app, enter};

        let mut app = app();
        enter(&mut app);
        let mut training = Training::new(TextFont::default());
        let id = String::from("campaign");
        let attempt = campaign::NodeAttempt { node: 1, attempt: 0 };
        training.watch_campaign = Some(id.clone());
        training.campaign_id = Some(id);
        training.watch_node = Some(attempt);
        training.selected.status = Some(("complete".into(), String::new()));
        training.campaign_details = Some(campaign::Details {
            scoring: [(attempt, campaign::Scoring::Checking(Some(campaign::PairProgress {
                done: 0, total: 72,
            })))].into(),
            ..default()
        });
        app.insert_resource(training).add_systems(Update, sync_run_progress);
        let label = app.world_mut().spawn((
            view::RunLabel::Progress, Text::default(), Node::default(), TextColor::default(),
        )).id();
        app.update();
        assert_eq!(app.world().get::<Text>(label).unwrap().0, "Новые арены · проверено пар 0 из 72");
        app.world_mut().resource_mut::<Training>().campaign_details.as_mut().unwrap().scoring.insert(
            attempt, campaign::Scoring::Checking(Some(campaign::PairProgress { done: 4, total: 72 })),
        );
        app.update();
        assert_eq!(app.world().get::<Text>(label).unwrap().0, "Новые арены · проверено пар 4 из 72");
    }

    #[test]
    fn new_metrics_refresh_the_details_without_replacing_the_drawer_or_tabs() {
        use bevy::ecs::system::RunSystemOnce;
        use super::super::integration_tests::{app, enter};

        let mut app = app();
        enter(&mut app);
        app.init_resource::<UiScale>().add_systems(Update, (update, sync_run_progress).chain());
        app.insert_resource(Training::new(TextFont::default()));
        app.world_mut().run_system_once(|mut commands: Commands| {
            let camera = commands.spawn_empty().id();
            spawn_sheet(&mut commands, camera);
        }).unwrap();
        let run = std::env::temp_dir().join(format!("rts-training-redraw-{}", std::process::id()));
        fs::create_dir_all(&run).unwrap();
        app.world_mut().resource_mut::<Laboratory>().training_open = true;
        {
            let mut training = app.world_mut().resource_mut::<Training>();
            training.reset_view(run.clone());
            training.selected.caught_up = true;
            training.selected.activity = data::Activity::Recent;
            training.details_open = true;
            training.last_poll = Some(Instant::now());
        }
        app.update();
        let (main, detail) = {
            let world = app.world_mut();
            let sheet = world.query::<&Sheet>().single(world).unwrap();
            (sheet.main, sheet.detail)
        };
        let initial_main_content = app.world().get::<Children>(main).unwrap()[0];
        {
            let world = app.world_mut();
            assert!(!world.query::<&Action>().iter(world).any(|action| matches!(action, Action::Start)));
        }
        let drawer = app.world().get::<Children>(detail).unwrap()[0];
        let parts = app.world().get::<Children>(drawer).unwrap();
        let tabs = parts[1];
        let plot = parts[2];
        let initial_plot = app.world().get::<Children>(plot).unwrap()[0];
        app.world_mut().get_mut::<ScrollPosition>(plot).unwrap().y = 23.;
        fs::write(run.join("events.jsonl"), concat!(
            "{\"type\":\"stage\",\"stage\":\"rl_walk\",\"label\":\"Ходьба\",\"total\":12}\n",
            "{\"type\":\"metric\",\"stage\":\"rl_walk\",\"step\":3,\"values\":{\"reward\":0.6}}\n",
        )).unwrap();
        let mut selected = data::read_delta(run.clone(), default(), false, false);
        selected.activity = data::Activity::Recent;
        let (sender, receiver) = mpsc::channel();
        sender.send(Scan {
            history: None,
            campaigns: None,
            campaign_details: None,
            watch_node: None,
            selected: Some(selected),
            pinned: None,
        }).unwrap();
        {
            let mut training = app.world_mut().resource_mut::<Training>();
            *training.scan.get_mut().unwrap() = Some(receiver);
            training.last_poll = Some(Instant::now());
        }
        app.update();
        assert_eq!(app.world().get::<Children>(main).unwrap()[0], initial_main_content);
        assert_eq!(app.world().get::<Children>(detail).unwrap()[0], drawer);
        assert_eq!(app.world().get::<Children>(drawer).unwrap()[1], tabs);
        assert_eq!(app.world().get::<ScrollPosition>(plot).unwrap().y, 23.);
        assert_ne!(app.world().get::<Children>(plot).unwrap()[0], initial_plot);
        assert_eq!(app.world().resource::<Training>().active_stage().unwrap().progress, 3);
        let world = app.world_mut();
        let progress = world.query::<(&view::RunLabel, &Text)>().iter(world)
            .find_map(|(label, text)| matches!(label, view::RunLabel::Progress).then_some(text)).unwrap();
        assert!(progress.0.starts_with("Обучение с подкреплением · Попыток 3 из 12"));
        assert_eq!(view::card_metric(world.resource::<Training>()).as_deref(),
            Some("Итог попытки 3 · награда +0.600"));

        use std::io::Write;
        let plot_content = app.world().get::<Children>(plot).unwrap()[0];
        let cursor = app.world().resource::<Training>().selected.cursor;
        writeln!(fs::OpenOptions::new().append(true).open(run.join("events.jsonl")).unwrap(),
                 "{}", r#"{"type":"live_attempt","stage":"rl_walk","ordinal":6,"tick":20,"label":"Овраг","reward":0.06,"walking_progress":{"elapsed":12,"remaining":412}}"#).unwrap();
        let (sender, receiver) = mpsc::channel();
        sender.send(Scan {
            history: None, campaigns: None, campaign_details: None, watch_node: None,
            selected: Some(data::read_delta(run.clone(), cursor, false, false)), pinned: None,
        }).unwrap();
        *app.world_mut().resource_mut::<Training>().scan.get_mut().unwrap() = Some(receiver);
        app.update();
        assert_eq!(app.world().get::<Children>(plot).unwrap()[0], plot_content);
        assert_eq!(app.world().get::<ScrollPosition>(plot).unwrap().y, 23.);
        let world = app.world_mut();
        let live = world.query::<(&view::RunLabel, &Text)>().iter(world)
            .find_map(|(label, text)| matches!(label, view::RunLabel::WalkingLive).then_some(text)).unwrap();
        assert_eq!(live.0, "Тренер · попытка 6\nОвраг\nТик 12 · до цели 412 вокс. · Награда +0.060");

        let cursor = app.world().resource::<Training>().selected.cursor;
        writeln!(fs::OpenOptions::new().append(true).open(run.join("events.jsonl")).unwrap(),
                 "{}", r#"{"type":"walking_trial","ordinal":7,"label":"Валуны","reward":0.1,"walking_progress":{"elapsed":96,"remaining":361}}"#).unwrap();
        let (sender, receiver) = mpsc::channel();
        sender.send(Scan {
            history: None, campaigns: None, campaign_details: None, watch_node: None,
            selected: Some(data::read_delta(run.clone(), cursor, false, false)), pinned: None,
        }).unwrap();
        *app.world_mut().resource_mut::<Training>().scan.get_mut().unwrap() = Some(receiver);
        app.update();
        assert_eq!(app.world().get::<Children>(main).unwrap()[0], initial_main_content);
        assert_eq!(app.world().get::<Children>(plot).unwrap()[0], plot_content);
        assert_eq!(app.world().get::<ScrollPosition>(plot).unwrap().y, 23.);
        let world = app.world_mut();
        let trial = world.query::<(&view::RunLabel, &Text)>().iter(world)
            .find_map(|(label, text)| matches!(label, view::RunLabel::WalkingLive).then_some(text)).unwrap();
        assert_eq!(trial.0, "Тренер · попытка 7 · без эфира\nВалуны\nТик 96 · до цели 361 вокс. · Награда +0.100");

        let (reports, settings) = {
            let world = app.world_mut();
            let mut buttons = world.query::<(Entity, &Action)>();
            let reports = buttons.iter(world)
                .find_map(|(entity, action)| matches!(action, Action::Tab(Tab::Reports)).then_some(entity));
            let settings = buttons.iter(world)
                .find_map(|(entity, action)| matches!(action, Action::Settings(true)).then_some(entity));
            (reports.unwrap(), settings.unwrap())
        };
        *app.world_mut().get_mut::<Interaction>(reports).unwrap() = Interaction::Pressed;
        app.update();
        assert!(app.world().resource::<Training>().tab == Tab::Reports);
        assert_eq!(app.world().get::<Children>(main).unwrap()[0], initial_main_content);
        assert_eq!(app.world().get::<Children>(detail).unwrap()[0], drawer);
        assert_eq!(app.world().get::<Children>(drawer).unwrap()[1], tabs);
        assert_eq!(app.world().get::<ScrollPosition>(plot).unwrap().y, 0.);

        app.world_mut().get_mut::<ScrollPosition>(plot).unwrap().y = 23.;
        *app.world_mut().get_mut::<Interaction>(settings).unwrap() = Interaction::Pressed;
        app.update();
        assert!(app.world().resource::<Training>().settings);
        assert_eq!(app.world().get::<Children>(detail).unwrap()[0], drawer);
        assert_eq!(app.world().get::<Children>(drawer).unwrap()[1], tabs);
        assert_eq!(app.world().get::<ScrollPosition>(plot).unwrap().y, 23.);
        let parameters = {
            let world = app.world_mut();
            let mut buttons = world.query::<(Entity, &Action)>();
            assert!(buttons.iter(world).any(|(_, action)| matches!(action, Action::Start)));
            assert!(!buttons.iter(world).any(|(_, action)| matches!(action, Action::EditNumber(_))));
            buttons.iter(world)
                .find_map(|(entity, action)| matches!(action, Action::LaunchParameters(true)).then_some(entity))
                .unwrap()
        };
        *app.world_mut().get_mut::<Interaction>(parameters).unwrap() = Interaction::Pressed;
        app.update();
        {
            let world = app.world_mut();
            assert!(world.query::<&Action>().iter(world).any(|action| matches!(action, Action::EditNumber(_))));
        }
        assert_eq!(app.world().get::<Children>(detail).unwrap()[0], drawer);
        assert_eq!(app.world().get::<ScrollPosition>(plot).unwrap().y, 23.);
        writeln!(fs::OpenOptions::new().append(true).open(run.join("events.jsonl")).unwrap(),
                 r#"{{"type":"stage","stage":"seeded_verify","label":"Новые арены","total":4}}"#).unwrap();
        let cursor = app.world().resource::<Training>().selected.cursor;
        let (sender, receiver) = mpsc::channel();
        sender.send(Scan {
            history: None, campaigns: None, campaign_details: None, watch_node: None,
            selected: Some(data::read_delta(run.clone(), cursor, false, false)), pinned: None,
        }).unwrap();
        *app.world_mut().resource_mut::<Training>().scan.get_mut().unwrap() = Some(receiver);
        app.update();
        assert_eq!(app.world().get::<Children>(drawer).unwrap()[1], tabs);
        assert_eq!(app.world().get::<ScrollPosition>(plot).unwrap().y, 23.);
        let world = app.world_mut();
        assert!(world.query::<&Action>().iter(world).any(|action| matches!(action, Action::Tab(Tab::Unseen))));
        fs::remove_dir_all(run).unwrap();
    }

    #[test]
    fn run_card_enables_live_playback_in_place_and_recordings_open_a_list() {
        use bevy::ecs::system::RunSystemOnce;
        use super::super::integration_tests::{app, enter};

        let mut app = app();
        enter(&mut app);
        app.init_resource::<UiScale>().add_systems(Update, update);
        let mut training = Training::new(TextFont::default());
        training.reset_view("live-card-test".into());
        training.selected.manifest = Some(serde_json::from_value(serde_json::json!({
            "schema": 1, "trainer": "battle", "profile": "quick", "started_at": "",
            "seed": 1, "threads": 2, "python": "test"
        })).unwrap());
        training.selected.caught_up = true;
        training.selected.activity = data::Activity::Recent;
        training.last_poll = Some(Instant::now());
        training.selected.add(serde_json::from_str(
            r#"{"type":"stage","stage":"prepare","label":"Подготовка","total":0}"#,
        ).unwrap());
        app.insert_resource(training);
        app.world_mut().resource_mut::<Laboratory>().training_open = true;
        app.world_mut().run_system_once(|mut commands: Commands| {
            let camera = commands.spawn_empty().id();
            spawn_sheet(&mut commands, camera);
        }).unwrap();
        app.update();
        let world = app.world_mut();
        world.run_system_once(sync_run_progress).unwrap();
        let live = world.query_filtered::<Entity, With<view::LiveButton>>().single(world).unwrap();
        let caption = world.query_filtered::<Entity, With<view::LiveCaption>>().single(world).unwrap();
        let recordings = world.query::<(Entity, &Action)>().iter(world)
            .find_map(|(entity, action)| matches!(action, Action::Recordings).then_some(entity)).unwrap();
        let metric = world.query::<(Entity, &view::RunLabel)>().iter(world)
            .find_map(|(entity, label)| matches!(label, view::RunLabel::Metric).then_some(entity)).unwrap();
        let control_width = world.get::<Node>(live).unwrap().width;
        assert_eq!(world.get::<ChildOf>(live).unwrap().parent(), world.get::<ChildOf>(recordings).unwrap().parent());
        assert_eq!(world.get::<Node>(live).unwrap().display, Display::Flex);
        assert!(world.get::<bevy::ui::InteractionDisabled>(live).is_some());
        assert_eq!(world.get::<Text>(caption).unwrap().0, "Эфир недоступен");
        {
            let mut training = world.resource_mut::<Training>();
            for line in [
                r#"{"type":"stage","stage":"league","label":"Лига","total":3}"#,
                r#"{"type":"generation","stage":"league","step":1,"count":4,"objective":"score"}"#,
                r#"{"type":"match_plan","stage":"league","step":1,"count":16}"#,
            ] {
                training.selected.add(serde_json::from_str(line).unwrap());
            }
        }
        world.run_system_once(sync_run_progress).unwrap();
        assert!(world.get::<bevy::ui::InteractionDisabled>(live).is_none());
        assert_eq!(world.get::<Text>(caption).unwrap().0, "Ждать эфир");
        world.resource_mut::<Training>().action(Action::BattleLive).unwrap();
        world.run_system_once(sync_run_progress).unwrap();
        assert_eq!(world.get::<Text>(caption).unwrap().0, "Отменить ожидание");
        world.resource_mut::<Training>().action(Action::BattleLive).unwrap();
        world.run_system_once(sync_run_progress).unwrap();
        assert_eq!(world.get::<Text>(caption).unwrap().0, "Ждать эфир");
        assert_eq!(world.get::<Text>(metric).unwrap().0, "Балл появится после первого боя.");
        {
            let mut training = world.resource_mut::<Training>();
            let mut push = |line: &str| training.selected.add(serde_json::from_str(line).unwrap());
            push(r#"{"type":"match","stage":"league","step":1,"id":"g0001-0001","arena":"a","side":"Allied","opponent":"Rules","outcome":1,"score":25}"#);
            push(r#"{"type":"live_battle","ordinal":6,"label":"Allied · a","tick":48,"stage":"league","step":1,"variant":[2,4]}"#);
        }
        world.run_system_once(sync_run_progress).unwrap();
        assert!(world.get::<bevy::ui::InteractionDisabled>(live).is_none());
        assert_eq!(world.get::<Text>(caption).unwrap().0, "Смотреть вживую");
        assert_eq!(world.get::<Text>(metric).unwrap().0, "Балл за последний бой +25.0");
        let sample = world.resource::<Training>().current_live_sample().unwrap();
        world.resource_mut::<Laboratory>().training_sample = Some(sample);
        world.run_system_once(sync_run_progress).unwrap();
        assert!(world.get::<bevy::ui::InteractionDisabled>(live).is_some());
        assert_eq!(world.get::<Text>(caption).unwrap().0, "Эфир открыт");
        world.resource_mut::<Laboratory>().training_sample = None;
        world.resource_mut::<Training>().selected.add(serde_json::from_str(
            r#"{"type":"live_battle","ordinal":6,"label":"Allied · a","tick":64,"end_hash":42,"stage":"league","step":1}"#,
        ).unwrap());
        world.run_system_once(sync_run_progress).unwrap();
        assert_eq!(world.get::<Text>(caption).unwrap().0, "Ждать эфир");
        assert!(world.get::<bevy::ui::InteractionDisabled>(live).is_none());
        world.resource_mut::<Training>().selected.add(serde_json::from_str(
            r#"{"type":"status","status":"complete","message":"Готово"}"#,
        ).unwrap());
        world.run_system_once(sync_run_progress).unwrap();
        assert!(world.get::<bevy::ui::InteractionDisabled>(live).is_some());
        assert_eq!(world.get::<Node>(live).unwrap().display, Display::Flex);
        assert_eq!(world.get::<Node>(live).unwrap().width, control_width);
        assert_eq!(world.get::<Text>(caption).unwrap().0, "Эфир завершён");
        *world.get_mut::<Interaction>(recordings).unwrap() = Interaction::Pressed;
        app.update();
        assert!(app.world().get::<view::LiveButton>(live).is_some());
        let training = app.world().resource::<Training>();
        assert!(training.details_open && training.tab == Tab::Attempts);
        assert!(training.pending_replay.is_none());
        assert!(app.world().resource::<Laboratory>().training_sample.is_none());
    }

    #[test]
    fn verification_keeps_live_control_disabled_and_points_to_course_replays() {
        use bevy::ecs::system::RunSystemOnce;
        use super::super::integration_tests::{app, enter};

        let mut app = app();
        enter(&mut app);
        app.init_resource::<UiScale>().add_systems(Update, update);
        let mut training = Training::new(TextFont::default());
        training.reset_view("course-check-card".into());
        training.last_poll = Some(Instant::now());
        for line in [
            r#"{"type":"stage","stage":"rl_verify","label":"Проверка","total":2,"preview":"course_checks"}"#,
            r#"{"type":"artifact","path":"check.rtsr","label":"Овраг","stage":"rl_verify","step":0,"kind":"walking-check"}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        app.insert_resource(training);
        app.world_mut().resource_mut::<Laboratory>().training_open = true;
        app.world_mut().run_system_once(|mut commands: Commands| {
            let camera = commands.spawn_empty().id();
            spawn_sheet(&mut commands, camera);
        }).unwrap();
        app.update();
        let world = app.world_mut();
        world.run_system_once(sync_run_progress).unwrap();
        let live = world.query_filtered::<Entity, With<view::LiveButton>>().single(world).unwrap();
        let hint = world.query::<(Entity, &view::RunLabel)>().iter(world)
            .find_map(|(entity, label)| matches!(label, view::RunLabel::Live).then_some(entity)).unwrap();
        assert_eq!(world.get::<Node>(live).unwrap().display, Display::Flex);
        assert!(world.get::<bevy::ui::InteractionDisabled>(live).is_some());
        assert_eq!(world.get::<Text>(hint).unwrap().0, "Записи появятся в «Трассах» по мере проверки.");
        world.resource_mut::<Training>().selected.add(serde_json::from_str(
            r#"{"type":"status","status":"complete","message":"Готово"}"#,
        ).unwrap());
        world.run_system_once(sync_run_progress).unwrap();
        assert_eq!(world.get::<Node>(live).unwrap().display, Display::Flex);
        assert!(world.get::<bevy::ui::InteractionDisabled>(live).is_some());
        assert_eq!(world.get::<Text>(hint).unwrap().0, "Сравнение и повторы — в «Метрики → Трассы».");
    }

    #[test]
    fn manual_broadcast_wait_ignores_earlier_stage_archives_and_expires_when_broadcasts_end() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("queued-rl-broadcast".into());
        training.selected.caught_up = true;
        training.selected.activity = data::Activity::Recent;
        let add = |t: &mut Training, event: &str| t.selected.add(serde_json::from_str(event).unwrap());
        add(&mut training, r#"{"type":"stage","stage":"rl_battle","label":"Самоигра","total":3,"preview":"live"}"#);
        add(&mut training, r#"{"type":"artifact","path":"old.rtsr","label":"Прошлый этап","stage":"league","step":4,"kind":"battle-attempt"}"#);
        training.action(Action::BattleLive).unwrap();
        assert!(training.awaiting_broadcast);
        assert!(!training.open_first_attempt().unwrap());
        assert!(training.pending_replay.is_none());

        add(&mut training, r#"{"type":"live_battle","ordinal":6,"label":"Танки 10×10","tick":48,"stage":"rl_battle","step":1}"#);
        assert!(training.open_first_attempt().unwrap());
        assert!(!training.awaiting_broadcast);
        assert!(matches!(training.pending_replay.take(), Some(ReplaySource::Battle(sample)) if sample.live == Some(6) && sample.follow));

        add(&mut training, r#"{"type":"live_battle","ordinal":6,"label":"Танки 10×10","tick":64,"end_hash":42,"stage":"rl_battle","step":1}"#);
        training.action(Action::BattleLive).unwrap();
        assert!(training.awaiting_broadcast);
        add(&mut training, r#"{"type":"stage","stage":"seeded_verify","label":"Проверка","total":3,"preview":"reports"}"#);
        assert!(training.open_first_attempt().unwrap());
        assert!(!training.awaiting_broadcast);
        assert!(training.pending_replay.is_none());
        assert!(training.action(Action::BattleLive).is_err());
    }

    #[test]
    fn stage_output_hints_distinguish_live_attempts_leaders_and_report_only_checks() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("output-timing".into());
        training.selected.manifest = Some(serde_json::from_str(
            r#"{"schema":1,"trainer":"battle","profile":"self-play","started_at":"","seed":1,"threads":2,"python":"test","parameters":{"algorithm":"PPO","decision_ticks":80,"watch_every":6}}"#,
        ).unwrap());
        for (stage, preview, expected) in [
            ("prepare", None, "На этапе подготовки 3D пока недоступно."),
            ("league", Some("leaders"), "По итогам отбора в «Записи 3D» появятся попытки лидеров."),
            ("league", Some("live"), "В эфир выходят отдельные попытки поколения."),
            ("nav_cma", Some("recordings"), "Попытки поколения можно открыть в «Записях 3D» после оценки."),
            ("seeded_verify", Some("reports"), "Проверка без записи 3D. Итоги появятся в «Файлах»."),
            ("seeded_verify", Some("arena_checks"), "Записи появятся в «Новых аренах» по мере проверки."),
            ("seeded_verify", Some("future_version"), "Проверка без записи 3D. Итоги появятся в «Файлах»."),
        ] {
            training.selected.add(serde_json::from_value(serde_json::json!({
                "type":"stage", "stage":stage, "label":"Готовится", "total":2, "preview":preview
            })).unwrap());
            assert_eq!(view::live_hint(&training, None, false), expected);
            if stage == "nav_cma" {
                assert_eq!(view::stage_progress(&training, training.active_stage().unwrap()).as_deref(),
                    Some("Поколений 0 из 2"));
            }
        }
        let earlier = training.selected.stages.iter().position(|stage| stage.id == "league").unwrap();
        training.selected.add(serde_json::from_str(
            r#"{"type":"metric","stage":"league","step":1,"values":{"champion":1.0}}"#,
        ).unwrap());
        let current = view::plot_stage(&training).unwrap();
        assert_eq!(training.selected.stages[current].id, "seeded_verify");
        assert_eq!(view::card_metric(&training).as_deref(), Some("Сводка появится после всех проверочных боёв."));
        training.stage = Some(earlier);
        assert_eq!(view::plot_stage(&training), Some(earlier));
        assert_eq!(view::live_hint(&training, Some(1), true), "В эфире · бой 1");
    }

    #[test]
    fn walking_card_waits_for_a_course_score() {
        let mut training = Training::new(TextFont::default());
        training.selected.manifest = Some(serde_json::from_str(
            r#"{"schema":1,"trainer":"walking","profile":"quick","started_at":"","seed":1,"threads":2,"python":"test"}"#,
        ).unwrap());
        training.selected.add(serde_json::from_str(
            r#"{"type":"stage","stage":"arena","label":"Начальная оценка","total":3}"#,
        ).unwrap());
        assert_eq!(view::card_metric(&training).as_deref(), Some("Балл появится после оценки трассы."));
        training.selected.add(serde_json::from_str(
            r#"{"type":"attempt","tape":"attempt-00000001.rtsr","label":"Овраг","stage":"arena","generation":0,"kind":"walking-attempt","sha256":"c","score":19.5}"#,
        ).unwrap());
        assert_eq!(view::card_metric(&training).as_deref(), Some("Балл за последний проход 19.500"));
    }

    #[test]
    fn walking_course_progress_links_only_retained_attempts_of_the_same_course_and_model() {
        let mut training = Training::new(TextFont::default());
        for line in [
            r#"{"type":"course_progress","step":0,"is_final":false,"weights":"start","courses":[{"id":7,"label":"Завалы","holdout":true,"score":15.0}]}"#,
            r#"{"type":"course_progress","step":5,"is_final":true,"weights":"end","courses":[{"id":7,"label":"Завалы","holdout":true,"score":22.25}]}"#,
            r#"{"type":"attempt","tape":"attempt-00000002.rtsr","label":"Завалы","stage":"arena","generation":0,"kind":"walking-attempt","sha256":"a","weights":"start","course":7}"#,
            r#"{"type":"attempt","tape":"attempt-00000003.rtsr","label":"Холмы","stage":"arena","generation":5,"kind":"walking-attempt","sha256":"b","weights":"end","course":6}"#,
            r#"{"type":"attempt","tape":"attempt-00000004.rtsr","label":"Завалы","stage":"arena","generation":5,"kind":"walking-attempt","sha256":"c","weights":"end","course":7}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        let course = &training.selected.courses[&7];
        assert!(course.holdout && course.points[&5].is_final);
        assert_eq!(course.points.keys().copied().collect::<Vec<_>>(), [0, 5]);
        assert_eq!(training.course_replay(7, &course.points[&0].weights), Some(0));
        assert_eq!(training.course_replay(7, &course.points[&5].weights), Some(2));
        assert_eq!(training.course_replay(7, "other"), None);
        training.selected.attempt_floor = Some(5);
        assert_eq!(training.course_replay(7, "end"), None);
    }

    #[test]
    fn course_picker_keeps_the_drawer_and_shows_only_the_selected_terrain_or_recordings() {
        use bevy::ecs::system::RunSystemOnce;
        use super::super::integration_tests::{app, enter};

        fn press(app: &mut App, predicate: impl Fn(&Action) -> bool) {
            let world = app.world_mut();
            let button = world.query_filtered::<(Entity, &Action), Without<bevy::ui::InteractionDisabled>>()
                .iter(world).find_map(|(id, action)| predicate(action).then_some(id)).unwrap();
            *world.get_mut::<Interaction>(button).unwrap() = Interaction::Pressed;
            app.update();
        }

        fn shown_courses(app: &mut App) -> std::collections::BTreeSet<usize> {
            let world = app.world_mut();
            world.query_filtered::<&Action, Without<bevy::ui::InteractionDisabled>>()
                .iter(world).filter_map(|action| match action {
                    Action::Course(id) => Some(*id),
                    _ => None,
                }).collect()
        }

        let mut app = app();
        enter(&mut app);
        app.init_resource::<UiScale>().add_systems(Update, update);
        let mut training = Training::new(TextFont::default());
        training.reset_view("picker-fixture".into());
        training.selected.caught_up = true;
        training.details_open = true;
        training.tab = Tab::Courses;
        let labels: Vec<_> = (0..48).map(|id| serde_json::json!({
            "id": id, "label": format!("Местность {} · Вариант {}", id / 6, id % 6),
            "holdout": true, "score": 1.0,
        })).collect();
        for (step, weights) in [(0, "early"), (1, "end")] {
            training.selected.add(serde_json::from_value(serde_json::json!({
                "type": "course_progress", "step": step, "is_final": step == 1, "weights": weights, "courses": labels,
            })).unwrap());
        }
        for line in [
            r#"{"type":"attempt","tape":"case-check.rtsr","label":"Проверка","stage":"rl_verify","generation":1,"kind":"walking-check","sha256":"fixture","course":19,"candidate":"candidate"}"#,
            r#"{"type":"attempt","tape":"early-generation.rtsr","label":"Проход","stage":"arena","generation":0,"kind":"walking-attempt","sha256":"fixture","course":25,"weights":"early"}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        app.insert_resource(training);
        app.world_mut().resource_mut::<Laboratory>().training_open = true;
        app.world_mut().run_system_once(|mut commands: Commands| {
            let camera = commands.spawn_empty().id();
            spawn_sheet(&mut commands, camera);
        }).unwrap();
        app.update();
        let detail = {
            let world = app.world_mut();
            world.query::<&Sheet>().single(world).unwrap().detail
        };
        let drawer = app.world().get::<Children>(detail).unwrap()[0];
        let parts = app.world().get::<Children>(drawer).unwrap();
        let (tabs, content) = (parts[1], parts[2]);
        assert_eq!(shown_courses(&mut app), (0..6).chain((6..48).step_by(6)).collect());
        press(&mut app, |action| matches!(action, Action::Course(18)));
        assert!(shown_courses(&mut app).contains(&19));
        press(&mut app, |action| matches!(action, Action::Course(19)));
        press(&mut app, |action| matches!(action, Action::CourseRecordings(Some(19))));
        assert_eq!(shown_courses(&mut app), [19, 25].into_iter().collect());
        {
            let world = app.world_mut();
            assert!(world.query::<&Action>().iter(world).any(|action| matches!(action, Action::BattleSample(0))));
        }
        press(&mut app, |action| matches!(action, Action::Course(25)));
        {
            let world = app.world_mut();
            assert!(world.query::<&Action>().iter(world).any(|action| matches!(action, Action::BattleSample(1))));
        }
        let training = app.world().resource::<Training>();
        assert_eq!(training.course, Some(25));
        assert!(training.course_recordings_only);
        assert!(training.pending_replay.is_none());
        assert_eq!(app.world().get::<Children>(detail).unwrap()[0], drawer);
        assert_eq!(app.world().get::<Children>(drawer).unwrap()[1], tabs);
        assert_eq!(app.world().get::<Children>(drawer).unwrap()[2], content);
        press(&mut app, |action| matches!(action, Action::CourseRecordings(None)));
        assert!(!app.world().resource::<Training>().course_recordings_only);
        assert!(shown_courses(&mut app).contains(&26));
    }

    #[test]
    fn walking_checks_compare_the_same_course_and_ignore_training_retention() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("course-checks".into());
        for line in [
            r#"{"type":"attempt","tape":"7-candidate.rtsr","label":"Завалы","stage":"verify","generation":0,"kind":"walking-check","sha256":"a","course":7,"candidate":"candidate"}"#,
            r#"{"type":"attempt","tape":"8-rules.rtsr","label":"Косогор","stage":"verify","generation":0,"kind":"walking-check","sha256":"b","course":8,"candidate":"rules","split":"MOBILITY_CHECK","score":-24.519231}"#,
            r#"{"type":"attempt","tape":"7-rules.rtsr","label":"Завалы","stage":"verify","generation":0,"kind":"walking-check","sha256":"c","course":7,"candidate":"rules"}"#,
            r#"{"type":"attempt","tape":"7-start.rtsr","label":"Модель в начале отбора · Завалы","stage":"verify","generation":0,"kind":"walking-check","sha256":"d","course":7,"candidate":"start"}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        training.selected.attempt_floor = Some(99);
        let (candidate, _) = training.course_check(7, "candidate").unwrap();
        let sample = training.battle_sample(candidate, false).unwrap();
        assert!(sample.walking && sample.verification);

        let mut lab = Laboratory::new(false);
        lab.training_sample = Some(sample);
        lab.replay.tape = Some(std::sync::Arc::new(sim_core::range_replay::Tape {
            start: 5, end: 100, tactics: None, end_hash: 0, snapshot: Vec::new(), records: Vec::new(),
            config: modding::explosion::ExplosionConfig::from_ron(
                include_str!("../../../../../../data/explosion.ron")
            ).unwrap(),
        }));
        lab.replay.position = Some(30);
        let (same, _) = training.course_check(7, "rules").unwrap();
        training.action(Action::BattleSample(same)).unwrap();
        assert_eq!(training.comparison_tick(&lab), Some(25));
        let (start, _) = training.course_check(7, "start").unwrap();
        training.action(Action::BattleSample(start)).unwrap();
        assert_eq!(training.comparison_tick(&lab), Some(25));
        let (different, _) = training.course_check(8, "rules").unwrap();
        assert_eq!(training.battle_sample(different, false).unwrap().context, "Проверка подвижности");
        training.action(Action::BattleSample(different)).unwrap();
        assert_eq!(training.comparison_tick(&lab), None);
    }

    #[test]
    fn replay_page_navigation_ignores_outdated_scans_and_clamps_to_available_replays() {
        let mut training = Training::new(TextFont::default());
        training.campaign_id = Some("fixture".into());
        training.campaign_details = Some(campaign::Details { more_replays: true, ..default() });
        training.action(Action::CampaignReplayPage(1)).unwrap();
        assert_eq!(training.campaign_replay_page, 1);
        assert!(training.visible_replay_page().is_none());
        assert!(training.action(Action::CampaignReplay(0)).is_err());
        let scan = |requested_page| Scan {
            history: None,
            campaigns: None,
            watch_node: None,
            campaign_details: Some(CampaignScan {
                id: "fixture".into(),
                requested_page,
                details: campaign::Details::default(),
                history: campaign::History::default(),
            }),
            selected: None,
            pinned: None,
        };
        training.apply_scan(scan(0));
        assert_eq!(training.campaign_replay_page, 1);
        assert!(training.visible_replay_page().is_none());
        training.apply_scan(scan(1));
        assert_eq!(training.campaign_replay_page, 0);
        assert!(training.visible_replay_page().is_some());
    }

    #[test]
    fn training_comparison_picks_a_compatible_reference_and_swaps_the_delta() {
        let mut training = Training::new(TextFont::default());
        for (path, trainer) in [
            ("a", "navigation"),
            ("b", "navigation"),
            ("c", "battle"),
            ("d", "navigation"),
        ] {
            let manifest = format!(
                "{{\"schema\":1,\"trainer\":\"{trainer}\",\"profile\":\"quick\",\"started_at\":\"2026-11-29T00:00:00+00:00\",\"seed\":1,\"threads\":1,\"python\":\"3\"}}"
            );
            training.history.push(Entry {
                path: path.into(),
                manifest: serde_json::from_str(&manifest).unwrap(),
            });
        }
        training.reset_view("a".into());
        training.select_tab(Tab::Comparison);
        training.action(Action::CompareChoose(2)).unwrap();
        assert!(training.pinned.is_none());
        training.action(Action::CompareChoose(1)).unwrap();
        let entries = [("a", 25), ("b", 15)];
        for (path, score) in entries {
            let event = format!(
                "{{\"type\":\"evaluation\",\"stage\":\"verify\",\"step\":1,\"id\":\"bridge\",\"split\":\"HOLDOUT\",\"values\":{{\"v5_score\":{score}}}}}"
            );
            let run = if path == "a" {
                &mut training.selected
            } else {
                training.pinned.as_mut().unwrap()
            };
            run.add(serde_json::from_str(&event).unwrap());
        }
        training.action(Action::CompareCase(0)).unwrap();
        assert_eq!(
            training.comparison.detail.as_ref().unwrap().scenario,
            "bridge"
        );
        let delta = |training: &Training| {
            comparison::summarize(
                training.paired_cases().unwrap().values(),
                comparison::Metric::Score,
            )
            .delta()
        };
        assert_eq!(delta(&training), Some(10.));
        training.action(Action::CompareSwap).unwrap();
        assert_eq!(delta(&training), Some(-10.));
        assert_eq!(
            training.comparison.detail.as_ref().unwrap().scenario,
            "bridge"
        );
        training.action(Action::CompareSplit(Some(0))).unwrap();
        training
            .action(Action::CompareMetric(comparison::Metric::Arrivals))
            .unwrap();
        training.action(Action::Page(0)).unwrap();
        training.action(Action::ComparePicker(true)).unwrap();
        training.action(Action::Page(2)).unwrap();
        assert_eq!(training.page, 0);
        assert_eq!(training.comparison.picker_page, 2);
        training.action(Action::CompareChoose(3)).unwrap();
        assert_eq!(training.pinned.as_ref().unwrap().path, PathBuf::from("d"));
        assert!(training.comparison.metric == comparison::Metric::Arrivals);
        assert!(
            matches!(&training.comparison.scope, comparison::Scope::Split(split) if split == "HOLDOUT")
        );
    }

    #[test]
    fn training_comparison_opens_the_record_from_b_without_changing_run_roles() {
        let mut training = Training::new(TextFont::default());
        let manifest = r#"{"schema":1,"trainer":"battle","profile":"quick","started_at":"2026-11-29T00:00:00+00:00","seed":1,"threads":1,"python":"3"}"#;
        for path in ["a", "b"] {
            training.history.push(Entry {
                path: path.into(),
                manifest: serde_json::from_str(manifest).unwrap(),
            });
        }
        training.reset_view("a".into());
        training.select_tab(Tab::Matches);
        training.action(Action::CompareChoose(1)).unwrap();
        for (column, score) in [25, -7].into_iter().enumerate() {
            let run = if column == 0 {
                &mut training.selected
            } else {
                training.pinned.as_mut().unwrap()
            };
            let event = format!(
                "{{\"type\":\"match\",\"stage\":\"verify\",\"step\":2,\"id\":\"final\",\"arena\":\"ridge\",\"side\":\"Enemy\",\"opponent\":\"Rules\",\"split\":\"HOLDOUT\",\"outcome\":0,\"score\":{score}}}"
            );
            run.add(serde_json::from_str(&event).unwrap());
        }
        training.action(Action::CompareVerifiedMatch(2, 0)).unwrap();
        assert!(training.tab == Tab::Comparison);
        assert_eq!(training.comparison.focus_side.as_deref(), Some("Enemy"));
        let detail = training.comparison.detail.as_ref().unwrap();
        assert_eq!(detail.split, "HOLDOUT");
        assert_eq!(detail.opponent, "Rules");
        training.action(Action::CompareMatch(0, 1)).unwrap();
        let source = training.comparison.source.as_ref().unwrap();
        assert_eq!(source.column, 1);
        assert_eq!(source.side, "Enemy");
        let cases = training.paired_cases().unwrap();
        let record = cases[training.comparison.detail.as_ref().unwrap()].sides[&source.side]
            [source.column]
            .source()
            .unwrap()
            .record(training.comparison_reference().unwrap())
            .unwrap();
        assert_eq!(record.score, -7.);
        assert_eq!(training.selected.path, PathBuf::from("a"));
        training.action(Action::CloseCompareMatch).unwrap();
        assert!(training.comparison.source.is_none());
        assert_eq!(
            training.comparison.detail.as_ref().unwrap().scenario,
            "ridge"
        );
        training.action(Action::CompareAllCases).unwrap();
        assert!(training.comparison.focus_side.is_none());
        assert!(training.comparison.detail.is_none());
    }

    #[test]
    fn training_keeps_the_named_metric_and_browses_sparse_points() {
        let mut training = Training::new(TextFont::default());
        let path = PathBuf::from("existing-run");
        training.reset_view(path.clone());
        for step in [2, 7, 12] {
            let event = format!(
                "{{\"type\":\"metric\",\"stage\":\"league\",\"step\":{step},\"values\":{{\"win_rate\":{step}}}}}"
            );
            training.selected.add(serde_json::from_str(&event).unwrap());
        }
        training.action(Action::Metric(0)).unwrap();
        training.selected.add(
            serde_json::from_str(
                r#"{"type":"metric","stage":"league","step":8,"values":{"population_best":12}}"#,
            )
            .unwrap(),
        );
        training.action(Action::StepPlot(-1)).unwrap();
        assert_eq!(training.metric.as_deref(), Some("win_rate"));
        assert_eq!(training.chart_step, Some(7));
        training.browse(path);
        assert_eq!(training.chart_step, Some(7));
        training.action(Action::StepPlot(1)).unwrap();
        assert_eq!(training.chart_step, Some(12));
    }

    #[test]
    fn training_live_spatial_waits_through_a_stale_journal_until_terminal() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("a".into());
        assert!(!training.live_motion_run());
        let manifest = r#"{"schema":1,"trainer":"navigation","profile":"quick","started_at":"2026-11-29T00:00:00+00:00","seed":1,"threads":1,"python":"3"}"#;
        training.history.push(Entry {
            path: "a".into(),
            manifest: serde_json::from_str(manifest).unwrap(),
        });
        training.selected.activity = data::Activity::Recent;
        assert!(training.live_motion_run());
        training.action(Action::SpatialFollow(true)).unwrap();
        assert!(training.spatial_follow && training.spatial.autoplay);

        training.spatial.open = true;
        training.selected.activity = data::Activity::Stale;
        assert!(!training.refresh_spatial());
        assert!(training.spatial_follow);
        training.selected.status = Some(("complete".into(), "done".into()));
        assert!(!training.refresh_spatial());
        training.selected.caught_up = true;
        assert!(training.refresh_spatial());
        assert!(!training.spatial_follow && !training.spatial.autoplay);
        training.action(Action::SpatialFollow(true)).unwrap();
        assert!(!training.spatial_follow);
    }

    #[test]
    fn battle_watch_starts_before_training_and_only_advances_to_duels_from_the_same_run() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("first-run".into());
        for (path, label, kind) in [
            ("start.rtsr", "До обучения", "battle-preview"),
            ("weights.ron", "Пакет", "checkpoint"),
            ("league.rtsr", "Матч лиги", "battle-league"),
            ("generation.rtsr", "Поколение", "battle-preview"),
        ] {
            training.selected.artifacts.push((path.into(), label.into(), "league".into(), 0, kind.into()));
        }
        training.action(Action::BattleWatch(false)).unwrap();
        let Some(ReplaySource::Battle(first)) = training.pending_replay.take() else {
            panic!("expected the first recorded match");
        };
        assert_eq!(first.index, 0);
        assert!(first.follow);
        let next = training.adjacent_battle_sample(&first, WatchAction::Next).unwrap();
        assert_eq!(next, 3);
        assert_eq!(training.adjacent_battle_sample(&first, WatchAction::Latest), Some(next));
        let later = training.battle_sample(next, false).unwrap();
        assert_eq!(training.adjacent_battle_sample(&later, WatchAction::Previous), Some(0));
        assert!(training.adjacent_battle_sample(&later, WatchAction::Next).is_none());
        let mut lab = Laboratory::new(false);
        lab.training_sample = Some(first.clone());
        lab.training_sample_done = Some(Instant::now() - Duration::from_secs(2));
        lab.training_watch.scrubbing = true;
        training.advance_battle_watch(&mut lab, false);
        assert!(training.replay_load.is_none());
        lab.report_replay_error("Состояние последнего тика не совпало с записью".into());
        assert_eq!(super::super::ui::watch_text(&lab, 47), lab.notice);
        assert!(lab.training_sample_done.is_none());
        assert!(!lab.training_sample.as_ref().unwrap().follow);

        training.action(Action::BattleSample(3)).unwrap();
        let Some(ReplaySource::Battle(single)) = training.pending_replay.take() else {
            panic!("expected the selected recorded match");
        };
        assert!(!single.follow);
        training.reset_view("other-run".into());
        assert!(training.adjacent_battle_sample(&first, WatchAction::Next).is_none());
    }

    #[test]
    fn motion_view_compares_first_and_last_weights_and_navigates_each_side() {
        let path = std::env::temp_dir().join(format!("rts-motion-versions-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let mut training = Training::new(TextFont::default());
        training.repo = None;
        training.reset_view(path.clone());
        training.selected.manifest = Some(serde_json::from_str(
            r#"{"schema":1,"trainer":"walking","profile":"quick","started_at":"2026-11-29T00:00:00+00:00","seed":1,"threads":1,"python":"3"}"#,
        ).unwrap());
        for file in ["start.ron", "mid.ron", "model.ron"] {
            fs::write(path.join(file), "model").unwrap();
            training.selected.artifacts.push((file.into(), file.into(), "arena".into(), 0, "checkpoint".into()));
        }
        training.selected.checkpoints = data::resolve_checkpoints(
            &path,
            training.selected.artifacts.iter().map(|item| &item.0),
        );
        training.action(Action::SpatialOpen(None)).unwrap();
        assert_eq!(training.spatial_versions, [Some(2), Some(0)]);
        training.action(Action::MotionVersion(0, -1)).unwrap();
        assert_eq!(training.spatial_versions, [Some(1), Some(0)]);
        training.action(Action::MotionVersion(1, 1)).unwrap();
        assert_eq!(training.spatial_versions, [Some(1), Some(1)]);
        training.selected.activity = data::Activity::Recent;
        training.action(Action::SpatialOpen(None)).unwrap();
        assert_eq!(training.spatial_versions, [Some(0), Some(0)]);
        assert!(training.spatial_follow);
        assert!(!training.refresh_spatial());
        training.spatial.completed = true;
        assert!(training.refresh_spatial());
        assert_eq!(training.spatial_versions, [Some(1), Some(0)]);

        let pinned = path.join("pinned");
        fs::create_dir(&pinned).unwrap();
        fs::write(pinned.join("reference.ron"), "baseline").unwrap();
        training.pinned = Some(Run {
            path: pinned.clone(),
            manifest: training.selected.manifest.clone(),
            checkpoints: data::resolve_checkpoints(&pinned, [&PathBuf::from("reference.ron")]),
            artifacts: vec![(
                "reference.ron".into(),
                "Эталон".into(),
                "arena".into(),
                0,
                "checkpoint".into(),
            )],
            ..default()
        });
        training.action(Action::SpatialOpen(None)).unwrap();
        let reference = training.spatial.input(1).unwrap().weights.clone();
        assert_eq!(reference, Some(pinned.join("reference.ron").canonicalize().unwrap()));
        fs::write(pinned.join("model.ron"), "new").unwrap();
        training.pinned.as_mut().unwrap().artifacts.push(
            ("model.ron".into(), "Итог".into(), "arena".into(), 1, "checkpoint".into())
        );
        training.spatial.completed = true;
        assert!(training.refresh_spatial());
        assert_eq!(training.spatial.input(1).unwrap().weights, reference);
        training.action(Action::MotionVersion(0, -1)).unwrap();
        assert_eq!(training.spatial.input(1).unwrap().weights, reference);
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn replay_training_watch_frames_the_arena_with_a_voxel_draft_open() {
        use super::super::{
            BlastRange, Definition, LabAction, Scene, Workshop, config,
            integration_tests::{app_with_base, click, enter}, orbit, panel,
        };

        let mut layout = Definition::stock().layout;
        layout.battle = true;
        layout.size = [128, 128, 128];
        layout.clear_min = [1, 1];
        layout.clear_max = [127, 127];
        layout.gun = [40, 24, 64];
        layout.gun_point = true;
        layout.target = [64, 16, 64];
        let sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
        let mut app = app_with_base(panel::hud::tests::app_with_scene(
            sim, Workshop::new(Some(layout.clone()), false),
        ));
        app.world_mut().resource_mut::<Laboratory>().definition.layout = layout;
        enter(&mut app);
        {
            let mut lab = app.world_mut().resource_mut::<Laboratory>();
            let lab = &mut *lab;
            lab.constructor.stand = false;
            let element = lab.constructor.catalog.iter()
                .find(|e| e.blocks.len() == 1 && e.units.is_empty() && e.shields.is_empty())
                .unwrap()
                .clone();
            lab.constructor.placed = vec![modding::laboratory::catalog::Placed {
                element,
                at: [384, 16, 336],
                turns: 0,
            }];
            lab.constructor.selected = Some(0);
            lab.constructor.action(LabAction::BeginVoxelEdit, &lab.definition, &mut lab.recipe).unwrap();
            orbit::frame(lab);
            assert!(lab.flying());
            lab.open_training_replay(
                Replay::default(),
                Some(BattleSample {
                    run: "training".into(),
                    attempt: None,
                    path: "start.rtsr".into(),
                    sha256: None,
                    live: None,
                    walking: false,
                    reinforcement: false,
                    walking_goal: None,
                    candidate_side: None,
                    team_role: None,
                    rules_control: false,
                    probe: None,
                    opening_choice: None,
                    tactical_decisions: Vec::new(),
                    tactic_titles: Vec::new(),
                    index: 0,
                    label: "До обучения".into(),
                    context: String::new(),
                    league: false,
                    verification: false,
                    follow: true,
                    campaign: None,
                }),
            )
            .unwrap();
            assert!(lab.editor_camera());
            assert!(!lab.flying());
        }

        for (walking, view, zoom) in [(false, 6, 1.0), (true, 1, 0.9)] {
            app.world_mut().resource_mut::<Laboratory>().training_sample.as_mut().unwrap().walking = walking;
            {
                let mut edit = app.world_mut().resource_mut::<Workshop>();
                edit.pan = Vec2::ONE;
                edit.zoom = 0.4;
            }
            click(&mut app, LabAction::Frame);
            assert_eq!(app.world().resource::<Scene>().view, view);
            let edit = app.world().resource::<Workshop>();
            assert_eq!(edit.pan, Vec2::ZERO);
            assert_eq!(edit.zoom, zoom);
        }
        let lab = app.world().resource::<Laboratory>();
        assert!(lab.constructor.voxel_editing());
        assert_eq!(lab.constructor.selected, Some(0));
        assert!(lab.tools.orbit.is_none());
    }

    #[test]
    fn training_battle_preview_uses_a_checkpoint_inside_the_run() {
        let path = std::env::temp_dir().join(format!("rts-battle-request-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        fs::write(path.join("model.ron"), "model").unwrap();
        let manifest = r#"{"schema":1,"trainer":"battle","profile":"quick","started_at":"2026-11-29T00:00:00+00:00","seed":1,"threads":1,"python":"3"}"#;
        let mut training = Training::new(TextFont::default());
        training.history.push(Entry {
            path: path.clone(),
            manifest: serde_json::from_str(manifest).unwrap(),
        });
        training.reset_view(path.clone());
        training.selected.add(serde_json::from_str(
            r#"{"type":"artifact","path":"model.ron","label":"Итог","stage":"league","step":1,"kind":"checkpoint"}"#,
        ).unwrap());
        training.selected.checkpoints =
            data::resolve_checkpoints(&path, [&PathBuf::from("model.ron")]);
        training.action(Action::BattleOpen(None)).unwrap();
        let request = training.pending_battle.take().unwrap();
        assert_eq!(request.weights, path.join("model.ron").canonicalize().unwrap());
        assert!(request.label.contains("model.ron"));
        fs::remove_file(path.join("model.ron")).unwrap();
        fs::remove_dir(path).unwrap();
    }

    #[test]
    fn training_battle_follow_emits_each_new_leader_once_and_stops_at_terminal() {
        let path = std::env::temp_dir().join(format!("rts-battle-follow-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        for file in ["checkpoint-0000.ron", "checkpoint-0001.ron", "model.ron"] {
            fs::write(path.join(file), "model").unwrap();
        }
        let manifest = r#"{"schema":1,"trainer":"battle","profile":"quick","started_at":"2026-11-29T00:00:00+00:00","seed":1,"threads":1,"python":"3"}"#;
        let mut training = Training::new(TextFont::default());
        training.history.push(Entry {
            path: path.clone(),
            manifest: serde_json::from_str(manifest).unwrap(),
        });
        training.reset_view(path.clone());
        training.selected.activity = data::Activity::Recent;
        let add = |training: &mut Training, file: &str| {
            training.selected.add(serde_json::from_str(&format!(
                "{{\"type\":\"artifact\",\"path\":\"{file}\",\"label\":\"Веса\",\"stage\":\"league\",\"step\":1,\"kind\":\"checkpoint\"}}"
            )).unwrap());
            training
                .selected
                .checkpoints
                .extend(data::resolve_checkpoints(&path, [&PathBuf::from(file)]));
        };
        add(&mut training, "checkpoint-0000.ron");
        let follow = BattleFollow {
            run: path.clone(),
            loaded: path.join("checkpoint-0000.ron").canonicalize().unwrap(),
        };
        let (keep, next) = training.battle_follow_step(follow);
        assert!(keep.is_some() && next.is_none());
        add(&mut training, "checkpoint-0001.ron");
        let (keep, next) = training.battle_follow_step(keep.unwrap());
        assert!(keep.is_none());
        let request = next.unwrap();
        assert!(request.follow);
        assert_eq!(request.weights, path.join("checkpoint-0001.ron").canonicalize().unwrap());
        let follow = BattleFollow {
            run: request.run,
            loaded: request.weights,
        };
        training.selected.status = Some(("complete".into(), "done".into()));
        let (keep, next) = training.battle_follow_step(follow);
        assert!(keep.is_none() && next.is_none());
        let follow = BattleFollow {
            run: path.clone(),
            loaded: path.join("checkpoint-0001.ron").canonicalize().unwrap(),
        };
        add(&mut training, "model.ron");
        let (keep, next) = training.battle_follow_step(follow);
        assert!(keep.is_none());
        assert!(!next.unwrap().follow);
        for file in ["checkpoint-0000.ron", "checkpoint-0001.ron", "model.ron"] {
            fs::remove_file(path.join(file)).unwrap();
        }
        fs::remove_dir(path).unwrap();
    }

    #[test]
    fn training_generic_parameters_adjust_reset_and_switch_choices() {
        let mut training = Training::new(TextFont::default());
        let learning_rate = training.trainers[0]
            .options
            .iter()
            .position(|option| option.id == "learning_rate")
            .unwrap();
        assert_eq!(training.parameter_display(learning_rate), "0.45");
        training.action(Action::Option(learning_rate, 1)).unwrap();
        assert_eq!(
            training.options.get("learning_rate"),
            Some(&data::Value::Number(0.5))
        );
        assert_eq!(data::Value::Number(0.0001).argument(), "0.0001");
        assert_eq!(
            data::Value::Number(1e-12)
                .argument()
                .parse::<f64>()
                .unwrap(),
            1e-12
        );
        assert!(!training.visible_numbers().contains(&NumberField::Parameter(learning_rate)));
        training.action(Action::Settings(true)).unwrap();
        assert!(training.visible_numbers().is_empty());
        training.action(Action::LaunchParameters(true)).unwrap();
        let fields = training.visible_numbers();
        assert_eq!(fields.get(3), Some(&NumberField::Budget(0)));
        assert!(fields.contains(&NumberField::Parameter(learning_rate)));
        assert!(fields.contains(&NumberField::Budget(3)));
        training.action(Action::Full(true)).unwrap();
        assert!(training.options.is_empty());

        let battle = training
            .trainers
            .iter()
            .position(|trainer| trainer.id == "battle")
            .unwrap();
        training.action(Action::Trainer(battle)).unwrap();
        let device = training.trainers[battle]
            .options
            .iter()
            .position(|option| option.id == "qat_device")
            .unwrap();
        assert_eq!(training.parameter_display(device), "CPU");
        training.action(Action::Option(device, 1)).unwrap();
        assert_eq!(training.parameter_display(device), "CUDA");
        assert_eq!(training.parameter_can_adjust(device), (true, false));
        training.action(Action::ResetBudget).unwrap();
        assert_eq!(training.parameter_display(device), "CPU");
        let pairs = training.trainers[battle]
            .options
            .iter()
            .position(|option| option.id == "target_pairs")
            .unwrap();
        assert_eq!(training.parameter_display(pairs), "Не задано · CLI");
    }

    #[test]
    fn training_stop_waits_until_the_runner_publishes_its_directory() {
        let path = std::env::temp_dir().join(format!("rts-ml-stop-{}", std::process::id()));
        assert!(!request_stop(&path).unwrap());
        fs::create_dir(&path).unwrap();
        assert!(request_stop(&path).unwrap());
        fs::remove_file(path.join("stop.request")).unwrap();
        fs::remove_dir(path).unwrap();
    }

    #[test]
    fn training_keeps_generation_and_candidate_context_between_views() {
        let mut training = Training::new(TextFont::default());
        for event in [
            r#"{"type":"stage","stage":"league","label":"League","total":8}"#,
            r#"{"type":"metric","stage":"league","step":7,"values":{"population_best":12}}"#,
            r#"{"type":"generation","stage":"league","step":7,"count":14,"objective":"score"}"#,
            r#"{"type":"candidate","stage":"league","step":7,"id":"c7","rank":1,"score":12}"#,
            r#"{"type":"match","stage":"league","step":7,"id":"c7","arena":"ridge","side":"Allied","opponent":"Rules","outcome":1,"score":12,"details":{"alive":[3,3],"damage":[0.1,0.2],"score_parts":[0,0,12,0]}}"#,
            r#"{"type":"match","stage":"league","step":7,"id":"c7","arena":"ridge","side":"Enemy","opponent":"Champion","outcome":-1,"score":-10}"#,
            r#"{"type":"generation","stage":"league","step":8,"count":14,"objective":"score"}"#,
        ] {
            training.selected.add(serde_json::from_str(event).unwrap());
        }
        training.select_tab(Tab::Matches);
        training.action(Action::MatchDetail(0)).unwrap();
        training.selected.add(serde_json::from_str(r#"{"type":"match","stage":"league","step":8,"id":"c8","arena":"ridge","side":"Allied","opponent":"Rules","outcome":0,"score":0}"#).unwrap());
        assert_eq!(view::generation(&training).unwrap().0.1, 7);
        assert_eq!(training.match_detail, Some(0));
        training
            .action(Action::InspectGeneration(Tab::Population, 0, 7))
            .unwrap();
        training.action(Action::Page(1)).unwrap();
        training.action(Action::Candidate(0)).unwrap();
        assert!(training.tab == Tab::Matches);
        assert_eq!(training.candidate.as_deref(), Some("c7"));
        training.action(Action::MatchDetail(0)).unwrap();
        assert_eq!(training.match_detail, Some(0));
        training.action(Action::Opponent(Some(0))).unwrap();
        assert_eq!(training.opponent.as_deref(), Some("Champion"));
        assert!(training.match_detail.is_none());
        assert_eq!(
            view::match_rows(true, view::generation(&training).unwrap().1),
            3
        );
        training.action(Action::BackToCandidates).unwrap();
        assert!(training.tab == Tab::Population);
        assert_eq!(training.page, 1);
        assert_eq!(view::generation(&training).unwrap().0.1, 7);
        assert!(training.opponent.is_none());
        training.action(Action::ShowChart).unwrap();
        assert!(training.tab == Tab::Curves);
        assert_eq!(training.chart_step, Some(7));
    }

    #[test]
    fn looplab_launch_distinguishes_admission_from_completion_and_failure() {
        let (url, message) = looplab_launch(&serde_json::json!({
            "status": "submitted",
            "launch": {"ok": true, "ui_url": "http://127.0.0.1:8765/#/run/rts"},
            "submission": {"ok": true}
        }));
        assert_eq!(url.as_deref(), Some("http://127.0.0.1:8765/#/run/rts"));
        assert_eq!(message, "Кандидат в очереди LoopLab");
        let (_, message) = looplab_launch(&serde_json::json!({
            "status": "started",
            "launch": {"ok": true},
            "submission": {"ok": false}
        }));
        assert!(message.contains("не завершились"));
    }

    #[test]
    fn looplab_background_command_stays_pending_until_a_reply_and_recovers_if_it_disconnects() {
        let mut training = Training::new(TextFont::default());
        let (sender, receiver) = mpsc::channel();
        training.looplab = Some(Mutex::new(receiver));
        training.auto_watch = true;
        assert!(!training.tick_looplab());
        assert!(training.looplab.is_some());
        assert!(training.auto_watch);
        drop(sender);
        assert!(training.tick_looplab());
        assert!(training.looplab.is_none());
        assert!(!training.auto_watch);
        assert!(training.notice.contains("Не получен ответ"));

        let (sender, receiver) = mpsc::channel();
        training.stop_request = Some(Mutex::new(receiver));
        assert!(!training.tick_looplab_stop());
        sender.send(Err("fixture stop failure".into())).unwrap();
        assert!(training.tick_looplab_stop());
        assert!(training.stop_request.is_none());
        assert!(training.notice.contains("fixture stop failure"));
        assert!(training.stop_receipt.is_none());
    }

    #[test]
    fn opening_the_looplab_url_reports_invalid_links_from_the_background() {
        let mut training = Training::new(TextFont::default());
        training.looplab_url = Some("file:///fixture".into());
        training.action(Action::LoopLabOpen).unwrap();
        let reply = training.open_result.get_mut().unwrap().take().unwrap();
        let error = reply.recv_timeout(Duration::from_secs(5)).unwrap().unwrap_err();
        assert!(error.contains("HTTP(S) URL"));
    }

    #[test]
    fn looplab_admission_follows_only_the_first_attempt_of_the_selected_run() {
        let mut response = serde_json::json!({
            "status": "submitted",
            "launch": {"ok": true, "run_id": "rts-live-1"},
            "submission": {"ok": true}
        });
        assert_eq!(submitted_run(&response).unwrap().id, "rts-live-1");
        response["status"] = "started".into();
        assert!(submitted_run(&response).is_none());
        response["status"] = "submitted".into();
        response["launch"]["run_id"] = "../older-run".into();
        assert!(submitted_run(&response).is_none());

        let mut training = Training::new(TextFont::default());
        training.reset_view("rts-live-1/nodes/node_0/ml-run".into());
        training.auto_watch = true;
        assert!(!training.open_first_attempt().unwrap());
        training.selected.artifacts.push((
            "attempt-00000001.rtsr".into(),
            "Попытка 1".into(),
            "league".into(),
            1,
            "battle-attempt".into(),
        ));
        assert!(training.open_first_attempt().unwrap());
        let Some(ReplaySource::Battle(sample)) = training.pending_replay.take() else {
            panic!("expected the newly recorded attempt");
        };
        assert_eq!(sample.run, training.selected.path);
        assert!(sample.follow);
        assert!(training.auto_watch);
    }

    #[test]
    fn battle_and_walking_keep_their_own_reinforcement_selection() {
        let mut training = Training::new(TextFont::default());
        let battle = training.trainers.iter().position(|trainer| trainer.id == "battle").unwrap();
        let walking = training.trainers.iter().position(|trainer| trainer.id == "walking").unwrap();
        training.action(Action::Trainer(battle)).unwrap();
        assert!(!training.reinforcement());
        training.action(Action::Reinforcement(true)).unwrap();
        assert!(training.reinforcement());
        training.action(Action::Trainer(walking)).unwrap();
        assert!(!training.reinforcement());
        training.action(Action::Reinforcement(true)).unwrap();
        training.action(Action::Trainer(battle)).unwrap();
        assert!(training.reinforcement());
        training.action(Action::Reinforcement(false)).unwrap();
        training.action(Action::Trainer(walking)).unwrap();
        assert!(training.reinforcement());
    }

    #[test]
    fn local_launch_leaves_the_workspace_open_until_a_recording_is_selected() {
        let temp = std::env::temp_dir().join(format!("rts-training-launch-{}", std::process::id()));
        let mut training = Training::new(TextFont::default());
        training.repo = Some(std::env::current_dir().unwrap());
        training.root = Some(temp.clone());
        // Start a real child without running QAT or requiring a GPU.
        let mut command = if cfg!(windows) {
            Command::new("cmd")
        } else {
            Command::new("sh")
        };
        if cfg!(windows) {
            command.args(["/C", "exit", "0"]);
        } else {
            command.args(["-c", "exit 0"]);
        }
        training.start_with(move |_| command).unwrap();
        let mut lab = Laboratory::new(false);
        lab.training_open = true;
        assert!(training.details_open && !training.auto_watch);
        training.selected.artifacts.push((
            "attempt-00000001.rtsr".into(),
            "Попытка 1".into(),
            "league".into(),
            1,
            "battle-attempt".into(),
        ));
        assert!(!training.open_first_attempt().unwrap());
        assert!(training.pending_replay.is_none());
        training.action(Action::BattleSample(0)).unwrap();
        training.start_replay_load(TrainingStart::First, ReplayLoadOrigin::Training).unwrap();
        let (sender, receiver) = mpsc::channel();
        sender.send(Ok(Replay::default())).unwrap();
        *training
            .replay_load
            .as_mut()
            .unwrap()
            .receiver
            .get_mut()
            .unwrap() = receiver;
        let mut game = super::super::integration_tests::app();
        assert!(training.drive_first_replay(&mut lab, &mut game.world_mut().resource_mut::<Scene>()));
        assert!(lab.training_sample.is_some());
        assert!(lab.training_open && training.details_open && !training.auto_watch);
        wait_for_local_trainer(&mut training);
        fs::remove_dir_all(temp).unwrap();
    }

    fn wait_for_local_trainer(training: &mut Training) {
        let start = Instant::now();
        while training.child.is_some() {
            assert!(start.elapsed() < Duration::from_secs(10), "local trainer did not finish");
            if !training.tick_child() {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    #[test]
    fn local_trainer_accepts_stop_before_the_run_directory_exists() {
        let temp = std::env::temp_dir().join(format!("rts-training-early-stop-{}", std::process::id()));
        let mut training = Training::new(TextFont::default());
        training.repo = Some(std::env::current_dir().unwrap());
        training.root = Some(temp.clone());
        let (resume, wait_before_launch) = mpsc::channel();
        training.start_with(move |_| {
            wait_before_launch.recv_timeout(Duration::from_secs(5)).unwrap();
            let mut command = Command::new(if cfg!(windows) { "python" } else { "python3" });
            command.args(["-c", r#"
import pathlib, sys, time
run = pathlib.Path(sys.argv[sys.argv.index('--run-dir') + 1])
time.sleep(0.25)
run.mkdir()
mark = run / 'stop.request'
deadline = time.monotonic() + 5
while not mark.is_file() and time.monotonic() < deadline:
    time.sleep(0.02)
sys.exit(0 if mark.is_file() and mark.read_text() == 'stop\n' else 1)
"#]);
            command
        }).unwrap();
        let path = training.selected.path.clone();
        assert!(!path.exists());
        assert!(training.start().is_err());
        assert!(!training.tick_child());
        training.action(Action::ConfirmStop(true)).unwrap();
        training.action(Action::Stop).unwrap();
        assert!(training.stopping);
        assert!(training.stop_target().is_none());
        assert!(!path.exists());

        resume.send(()).unwrap();
        wait_for_local_trainer(&mut training);
        assert!(training.child_exits[&path].success());
        assert!(!training.stopping);
        assert_eq!(fs::read(path.join("stop.request")).unwrap(), b"stop\n");
        fs::remove_file(path.join("stop.request")).unwrap();
        fs::remove_dir(path).unwrap();
        fs::remove_dir(temp).unwrap();
    }

    #[test]
    fn local_trainer_spawn_failure_clears_the_running_state() {
        let temp = std::env::temp_dir().join(format!("rts-training-spawn-error-{}", std::process::id()));
        let mut training = Training::new(TextFont::default());
        training.repo = Some(std::env::current_dir().unwrap());
        training.root = Some(temp.clone());
        let missing = temp.join("missing-python");
        training.start_with(move |_| Command::new(missing)).unwrap();
        wait_for_local_trainer(&mut training);
        assert!(!training.auto_watch);
        assert!(training.configuring());
        assert!(training.notice.contains("Python не запустился"));
        fs::remove_dir(temp).unwrap();
    }

    fn key(code: KeyCode) -> KeyboardInput {
        KeyboardInput {
            key_code: code,
            logical_key: bevy::input::keyboard::Key::Space,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        }
    }

    #[test]
    fn invalid_number_blur_keeps_stop_available_and_tab_steps_visible_fields() {
        let mut training = Training::new(TextFont::default());
        training.action(Action::Settings(true)).unwrap();
        training.action(Action::LaunchParameters(true)).unwrap();
        training.auto_watch = true;
        training.begin_number_edit(NumberField::Budget(2));
        training.number_edit.as_mut().unwrap().text = "3".into();
        assert!(training.action(Action::Start).is_err());
        assert!(training.number_edit.is_some());
        let (stop, stop_requests) = mpsc::channel();
        let (_updates, receiver) = mpsc::channel();
        training.child = Some(LocalTrainer {
            path: training.selected.path.clone(),
            trainer: "walking".into(),
            stop,
            updates: Mutex::new(receiver),
        });
        training.action(Action::ConfirmStop(true)).unwrap();
        training.action(Action::Stop).unwrap();
        assert!(!training.auto_watch);
        assert!(training.stopping);
        stop_requests.try_recv().unwrap();
        training.child = None;
        assert!(training.number_edit.is_none());
        assert!(training.number_error.is_some());
        training.begin_number_edit(NumberField::Budget(1));
        assert!(training.number_input(&key(KeyCode::ArrowUp), true, false));
        assert_eq!(
            training.number_edit.as_ref().unwrap().text,
            (training.budget_value(1) + 10).to_string()
        );
        assert!(training.number_input(&key(KeyCode::ArrowDown), false, false));
        assert!(training.number_input(&key(KeyCode::Tab), false, false));
        assert!(training.number_edit.as_ref().unwrap().field == NumberField::Budget(2));
        let events = [
            KeyCode::Space,
            KeyCode::F9,
            KeyCode::ArrowLeft,
            KeyCode::KeyX,
            KeyCode::Delete,
        ]
        .map(key);
        let mut keys = ButtonInput::default();
        for event in &events {
            keys.press(event.key_code);
        }
        training.capture_number_keys(&mut keys, events.iter());
        for event in events {
            assert!(!keys.pressed(event.key_code));
            assert!(!keys.just_pressed(event.key_code));
        }
        assert!(training.number_input(&key(KeyCode::Tab), true, false));
        assert!(training.number_edit.as_ref().unwrap().field == NumberField::Budget(1));

        // Ctrl+Q must not be swallowed or appended into the edited number, leaving the chord for frontend::input.
        let before_text = training.number_edit.as_ref().unwrap().text.clone();
        let quit_ev = [key(KeyCode::KeyQ)];
        let mut quit_keys = ButtonInput::default();
        quit_keys.press(KeyCode::ControlLeft);
        quit_keys.press(KeyCode::KeyQ);
        training.capture_number_keys(&mut quit_keys, quit_ev.iter());
        assert!(quit_keys.pressed(KeyCode::ControlLeft));
        assert!(quit_keys.just_pressed(KeyCode::KeyQ));
        assert_eq!(training.number_edit.as_ref().unwrap().text, before_text);
    }

    #[test]
    fn looplab_stop_requires_the_original_active_attempt_and_launch_receipt() {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;

        let mut training = Training::new(TextFont::default());
        training.external_root = Some("fixture-runs".into());
        training.watch_campaign = Some("own-run".into());
        training.campaign_id = Some("own-run".into());
        training.campaign_details = Some(campaign::Details {
            active_attempt: Some(campaign::NodeAttempt { node: 5, attempt: 0 }),
            ..default()
        });
        assert!(training.stop_target().is_none());
        let (sender, receiver) = mpsc::channel();
        training.looplab = Some(Mutex::new(receiver));
        sender.send(Ok(LoopLabReply {
            status: ExitStatus::from_raw(0),
            report: Ok(serde_json::json!({
                "status": "submitted",
                "launch": {"ok": true, "run_id": "own-run", "generation": "generation-a"},
                "submission": {"ok": true}
            })),
        })).unwrap();
        assert!(training.tick_looplab());
        assert_eq!(training.watch_campaign.as_deref(), Some("own-run"));
        assert_eq!(training.campaign_id.as_deref(), Some("own-run"));
        training.campaign_details = Some(campaign::Details {
            active_attempt: Some(campaign::NodeAttempt { node: 5, attempt: 0 }),
            ..default()
        });
        training.action(Action::ConfirmStop(true)).unwrap();
        assert!(training.confirm_stop.is_some());
        let (sender, receiver) = mpsc::channel();
        training.stop_request = Some(Mutex::new(receiver));
        sender.send(Ok(LoopLabReply {
            status: ExitStatus::from_raw(0),
            report: Ok(serde_json::json!({
                "ok": true, "run_id": "own-run", "node_id": 5, "attempt": 0,
                "command_status": "succeeded"
            })),
        })).unwrap();
        assert!(training.tick_looplab_stop());
        assert!(training.notice.contains("LoopLab подтвердил остановку узла №5"));
        assert!(training.stop_target().is_none());
        assert!(training.watched_attempt_stopped());
        training.campaign_details.as_mut().unwrap().active_attempt =
            Some(campaign::NodeAttempt { node: 5, attempt: 1 });
        assert!(training.action(Action::Stop).is_err());
        assert!(training.stop_request.is_none());
        assert!(!training.watched_attempt_stopped());
        training.campaign_id = Some("different-run".into());
        assert!(training.stop_target().is_none());
    }

    #[test]
    fn viewer_reports_match_results_before_the_generation_finishes() {
        let mut run = Run::default();
        for line in [
            r#"{"type":"stage","stage":"league","label":"League","total":2}"#,
            r#"{"type":"generation","stage":"league","step":1,"count":1,"objective":"score"}"#,
            r#"{"type":"match","stage":"league","step":1,"id":"g0001-0001","arena":"arena","side":"Allied","opponent":"Rules","outcome":1,"score":25}"#,
        ] {
            run.add(serde_json::from_str(line).unwrap());
        }
        assert_eq!(view::latest_metric(&run), "Сыграно боёв 1 · Балл последнего +25.0");
        for line in [
            r#"{"type":"candidate","stage":"league","step":1,"id":"g0001-0001","rank":1,"score":25,"values":{}}"#,
            r#"{"type":"metric","stage":"league","step":1,"values":{"champion":25}}"#,
        ] {
            run.add(serde_json::from_str(line).unwrap());
        }
        assert_eq!(view::latest_metric(&run), "Эволюционный отбор в боях · Лидер отбора 25.000 · поколение 1");
    }

    #[test]
    fn unseen_comparison_opens_the_recording_for_the_exact_model_arena_and_side() {
        let mut training = Training::new(TextFont::default());
        for line in [
            r#"{"type":"attempt","tape":"old.rtsr","label":"Итог","stage":"verify","generation":2,"kind":"battle-attempt","candidate":"candidate","arena":"a","side":"Allied","sha256":"old"}"#,
            r#"{"type":"attempt","tape":"candidate-red.rtsr","label":"Обученная модель","stage":"seeded_verify","generation":0,"kind":"battle-attempt","candidate":"candidate","arena":"a","side":"Enemy","sha256":"red"}"#,
            r#"{"type":"attempt","tape":"stock-blue.rtsr","label":"Текущая модель","stage":"seeded_verify","generation":0,"kind":"battle-attempt","candidate":"stock","arena":"a","side":"Allied","sha256":"stock"}"#,
            r#"{"type":"attempt","tape":"candidate-blue.rtsr","label":"Обученная модель","stage":"seeded_verify","generation":0,"kind":"battle-attempt","candidate":"candidate","arena":"a","side":"Allied","sha256":"blue"}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        assert!(training.unseen_replay("stock", "a", "Enemy").is_none());
        assert!(training.unseen_replay("candidate", "b", "Allied").is_none());
        let index = training.unseen_replay("candidate", "a", "Allied").unwrap();
        let replay = training.battle_sample(index, false).unwrap();
        assert_eq!(replay.sha256.as_deref(), Some("blue"));
        assert_eq!(replay.candidate_side, Some(0));
        assert_eq!(replay.label, "Обученная модель");
        assert!(replay.verification);

        let mut lab = Laboratory::new(false);
        lab.training_sample = Some(replay);
        lab.replay.tape = Some(std::sync::Arc::new(sim_core::range_replay::Tape {
            start: 5, end: 100, tactics: None, end_hash: 0, snapshot: Vec::new(), records: Vec::new(),
            config: modding::explosion::ExplosionConfig::from_ron(
                include_str!("../../../../../../data/explosion.ron")
            ).unwrap(),
        }));
        lab.replay.position = Some(26);
        let stock = training.unseen_replay("stock", "a", "Allied").unwrap();
        training.action(Action::BattleSample(stock)).unwrap();
        assert_eq!(training.comparison_tick(&lab), Some(21));
        lab.replay.target = Some(35);
        assert_eq!(training.comparison_tick(&lab), None);
        lab.replay.target = None;
        let other_side = training.unseen_replay("candidate", "a", "Enemy").unwrap();
        training.action(Action::BattleSample(other_side)).unwrap();
        assert_eq!(training.comparison_tick(&lab), None);
    }

    #[test]
    fn opening_check_archives_compare_against_the_rules() {
        let mut training = Training::new(TextFont::default());
        training.history.push(Entry {
            path: "verified-opening".into(),
            manifest: serde_json::from_str(r#"{
                "schema":1,"trainer":"battle","profile":"opening-check","started_at":"2026-12-06",
                "seed":73301,"threads":2,"python":"3.11"
            }"#).unwrap(),
        });
        training.action(Action::Browse(0)).unwrap();
        assert!(training.tab == Tab::Unseen && training.details_open);
        training.selected.add(serde_json::from_str(r#"{
            "type":"attempt","tape":"rules.rtsr","label":"Обычные правила","stage":"seeded_verify",
            "generation":0,"kind":"battle-attempt","candidate":"rules","arena":"a","side":"Allied",
            "sha256":"rules"
        }"#).unwrap());
        assert_eq!(training.unseen_reference().0, "rules");
        let index = training.unseen_replay("rules", "a", "Allied").unwrap();
        let replay = training.battle_sample(index, false).unwrap();
        assert!(replay.verification && replay.rules_control);
        assert!(!replay.live());
    }

    #[test]
    fn contact_check_compares_with_the_unchanged_tactical_order() {
        let mut training = Training::new(TextFont::default());
        training.history.push(Entry {
            path: "verified-contact".into(),
            manifest: serde_json::from_str(r#"{
                "schema":1,"trainer":"battle","profile":"contact-check","started_at":"2026-12-06",
                "seed":73309,"threads":2,"python":"3.11"
            }"#).unwrap(),
        });
        training.action(Action::Browse(0)).unwrap();
        assert!(training.tab == Tab::Unseen && training.details_open);
        assert_eq!(training.unseen_reference(), ("stock", "Без смены приказа"));
        training.selected.add(serde_json::from_str(r#"{
            "type":"attempt","tape":"control.rtsr","label":"Без смены приказа","stage":"seeded_verify",
            "generation":0,"kind":"battle-attempt","candidate":"stock","arena":"a","side":"Allied",
            "sha256":"control"
        }"#).unwrap());
        let index = training.unseen_replay("stock", "a", "Allied").unwrap();
        let replay = training.battle_sample(index, false).unwrap();
        assert!(replay.verification && !replay.rules_control && !replay.live());
        assert_eq!(replay.team_role, Some("штатный приказ"));
        training.selected.add(serde_json::from_str(r#"{
            "type":"attempt","tape":"candidate.rtsr","label":"Проверяемый приказ","stage":"seeded_verify",
            "generation":0,"kind":"battle-attempt","candidate":"candidate","arena":"a","side":"Allied",
            "sha256":"candidate"
        }"#).unwrap());
        let index = training.unseen_replay("candidate", "a", "Allied").unwrap();
        let replay = training.battle_sample(index, false).unwrap();
        assert_eq!(replay.team_role, Some("проверяемый приказ"));
    }

    #[test]
    fn unrecorded_battle_updates_the_ppo_card_without_offering_a_tape() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("unrecorded-ppo".into());
        training.selected.activity = data::Activity::Recent;
        training.selected.manifest = serde_json::from_str(
            r#"{"schema":1,"trainer":"battle","profile":"self-play","started_at":"","seed":3,"threads":1,"python":"test","parameters":{"algorithm":"PPO"}}"#,
        ).unwrap();
        for line in [
            r#"{"type":"stage","stage":"rl_battle","label":"Самоигра","total":2,"preview":"live"}"#,
            r#"{"type":"battle_trial","ordinal":2,"step":1,"label":"Танки 10×10 · Модель за красных","tick":80,"opponent":"Обычные правила","battle_progress":{"alive":[9,10],"armed":[8,10],"damage":[0.2,0.1]},"finished":false}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        let live = view::battle_live_metric(&training.selected).unwrap();
        assert!(live.starts_with("Раунд 1 · бой 2 · без эфира · тик 80\nТанки 10×10 · Модель за красных\nСоперник · Обычные правила"));
        assert!(live.contains("Награда в конце боя · +1 победа · 0 ничья · −1 поражение"));
        assert!(training.selected.live_attempts.is_empty());
        assert!(training.live_entry().is_none());
        training.selected.add(serde_json::from_str(
            r#"{"type":"match","stage":"rl_battle","step":1,"id":"battle-1","arena":"tanks10","side":"Allied","opponent":"Rules","outcome":-1,"score":-284}"#,
        ).unwrap());
        assert_eq!(view::card_metric(&training).as_deref(), Some("Последний бой раунда 1 · поражение · награда -1"));
        for line in [
            r#"{"type":"battle_trial","ordinal":2,"step":1,"label":"Танки","tick":360,"finished":true}"#,
            r#"{"type":"battle_trial","ordinal":2,"step":1,"label":"Запоздалый кадр","tick":380,"battle_progress":{"alive":[1,1],"armed":[1,1],"damage":[0.2,0.1]},"finished":false}"#,
            r#"{"type":"metric","stage":"rl_battle","step":1,"values":{"battle_reward":0.5}}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        assert!(view::battle_live_metric(&training.selected).is_none());
        assert_eq!(view::card_metric(&training).as_deref(), Some("Итог раунда 1 · средняя награда +0.50"));
    }

    #[test]
    fn battle_progress_and_playing_variant_keep_their_own_generation() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("watched-league".into());
        for line in [
            r#"{"type":"stage","stage":"league","label":"Лига","total":3}"#,
            r#"{"type":"generation","stage":"league","step":1,"count":4,"objective":"score"}"#,
            r#"{"type":"match_plan","stage":"league","step":1,"count":16}"#,
            r#"{"type":"match","stage":"league","step":1,"id":"g0001-0001","arena":"arena","side":"Allied","opponent":"Rules","outcome":1,"score":25}"#,
            r#"{"type":"live_battle","ordinal":6,"label":"Allied · arena","tick":48,"stage":"league","step":1,"variant":[2,4]}"#,
            r#"{"type":"attempt","tape":"battle-attempts/attempt-00000006.rtsr","label":"arena","stage":"league","generation":1,"kind":"battle-attempt","ordinal":6,"score":12,"sha256":"test","variant":[2,4]}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        assert_eq!(view::latest_metric(&training.selected), "Поколение 1 из 3 · Бои 1 из 16 · Балл за последний бой +25.0");
        let live = training.live_sample(6, false).unwrap();
        let saved = training.battle_sample(0, false).unwrap();
        assert!(live.context.ends_with("поколение 1 · вариант 2 из 4"));
        assert!(saved.context.ends_with("поколение 1 · вариант 2 из 4 · Итоговый балл 12.0"));

        for line in [
            r#"{"type":"generation","stage":"league","step":2,"count":4,"objective":"score"}"#,
            r#"{"type":"match_plan","stage":"league","step":2,"count":24}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        assert_eq!(view::latest_metric(&training.selected), "Поколение 2 из 3 · Бои 0 из 24");
        assert!(live.context.ends_with("поколение 1 · вариант 2 из 4"));
    }

    #[test]
    fn viewer_waits_for_the_active_stage_first_measurement() {
        let mut run = Run::default();
        for line in [
            r#"{"type":"stage","stage":"qat","label":"QAT","total":1}"#,
            r#"{"type":"metric","stage":"qat","step":1,"values":{"loss":199.599}}"#,
            r#"{"type":"stage","stage":"arena","label":"Arena","total":3}"#,
        ] {
            run.add(serde_json::from_str(line).unwrap());
        }
        assert_eq!(view::latest_metric(&run), "Начальная оценка · Жду первый замер");
        run.add(serde_json::from_str(
            r#"{"type":"metric","stage":"arena","step":1,"values":{"baseline":223.96}}"#,
        ).unwrap());
        assert_eq!(view::latest_metric(&run), "Начальная оценка · Базовый контроллер 223.960 · шаг 1");
    }

    #[test]
    fn battle_team_readout_uses_installed_replay_units_and_preserves_candidate_side() {
        use modding::explosion::ExplosionConfig;
        use modding::range::RangeLayout;
        use sim_core::blast::BlastRange;

        let config = ExplosionConfig::from_ron(include_str!("../../../../../../data/explosion.ron")).unwrap();
        let mut layout = RangeLayout::from_ron(include_str!("../../../../../../data/range-cover.ron")).unwrap();
        layout.units[0].allied = true;
        layout.units[2].allied = true;
        let mut sim = BlastRange::with_layout(config, layout).unwrap();
        sim.units[0].status.weapon = false;
        sim.units[2].status.alive = false;
        sim.units[1].status.alive = true;
        sim.units[1].status.weapon = true;
        sim.units[3].status.alive = false;

        let mut training = Training::new(TextFont::default());
        for line in [
            r#"{"type":"stage","stage":"rl_battle","label":"Самоигра","total":1}"#,
            r#"{"type":"live_battle","ordinal":1,"label":"Enemy · arena","tick":0,"stage":"rl_battle","step":1,"opening_choice":{"tactic":"Штатная модель","reason":"exploration","opponent":"Обычные правила"}}"#,
            r#"{"type":"live_battle","ordinal":1,"label":"Enemy · arena","tick":12,"stage":"rl_battle","step":1,"battle_progress":{"alive":[1,1],"armed":[0,1],"damage":[0.6,0.7]}}"#,
            r#"{"type":"attempt","tape":"battle-attempts/attempt-00000001.rtsr","label":"arena","stage":"rl_battle","generation":1,"kind":"battle-attempt","sha256":"ok","side":"Enemy","opening_choice":{"tactic":"Штатная модель","reason":"exploration","opponent":"Обычные правила"}}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        let live = training.live_sample(1, false).unwrap();
        let sealed = training.battle_sample(0, false).unwrap();
        assert_eq!(live.candidate_side, Some(1));
        assert_eq!(sealed.candidate_side, live.candidate_side);
        assert_eq!(sealed.opening_choice, live.opening_choice);
        assert_eq!(view::battle_live_metric(&training.selected).as_deref(), Some(
            "Тренер · бой 1 · тик 12\nСиние   1 в строю · 0 с орудием · урон 60%\nКрасные   1 в строю · 1 с орудием · урон 70%"
        ));
        let mut lab = Laboratory::new(false);
        lab.training_sample = Some(live);
        assert!(watch_battle_teams(&lab, &sim).is_none());
        lab.replay.position = Some(sim.tick);
        let teams = watch_battle_teams(&lab, &sim).unwrap();
        let role = sealed.candidate_side;
        assert_eq!(ui::watch_team_text(&teams[0], 0, role, "модель"), "Синие · соперник · 1/2 в строю · 0 с орудием · урон 50%");
        assert_eq!(ui::watch_team_text(&teams[1], 1, role, "модель"), "Красные · модель · 1/2 в строю · 1 с орудием · урон 50%");
        assert_eq!(ui::watch_team_text(&teams[1], 1, role, "правила"), "Красные · правила · 1/2 в строю · 1 с орудием · урон 50%");
        lab.training_watch.has_battle = true;
        lab.training_watch.command = Some(WatchAction::Decisions);
        training.advance_battle_watch(&mut lab, false);
        assert!(lab.training_watch.show_decisions);
        sim.battle.actors[1].order = sim_core::blast::battle::Order::Attack(0);
        sim.battle.actors[1].target = Some(0);
        sim.units[1].motion.destination = Some([70, 120]);
        sim.units[1].motion.path = vec![[20, 40], [45, 80], [70, 120]];
        sim.units[1].motion.cursor = 1;
        let selection = battle_review::selection(&lab, &sim).unwrap();
        assert_eq!((selection.id, selection.target()), (1, Some(0)));
        assert_eq!(selection.next, Some([45, 80]));
        let caption = battle_review::caption(&lab, &sim);
        assert!(caption.starts_with("Тактика на старте · Штатная модель (пробный выбор при обучении) · Соперник — Обычные правила\n"));
        assert!(caption.contains("К точке 70, 120"));
        lab.training_watch.review_actor = Some(0);
        assert_eq!(battle_review::selection(&lab, &sim).unwrap().id, 0);
        sim.units[0].status.alive = false;
        assert!(battle_review::selection(&lab, &sim).is_none());
        assert!(battle_review::caption(&lab, &sim).contains("выбыл"));
        lab.training_replay_pending = Some(false);
        assert!(watch_battle_teams(&lab, &sim).is_none());
        assert!(battle_review::caption(&lab, &sim).is_empty());
        training.selected.add(serde_json::from_str(
            r#"{"type":"live_battle","ordinal":1,"label":"Enemy · arena","tick":13,"stage":"rl_battle","step":1,"battle_progress":{"alive":[0,1],"armed":[1,1],"damage":[1.1,0.7]}}"#
        ).unwrap());
        assert!(view::battle_live_metric(&training.selected).is_none());
    }

    #[test]
    fn replay_keeps_its_course_and_score_when_the_run_moves_on() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("watched-walk".into());
        training.selected.activity = data::Activity::Recent;
        training.selected.add(serde_json::from_str(
            r#"{"type":"live_attempt","ordinal":6,"tape":"attempts/attempt-00000006.live.rtsr","label":"Овраг","tick":48,"stage":"pycma_intact","step":2,"split":"HOLDOUT"}"#,
        ).unwrap());
        let mut lab = Laboratory::new(false);
        lab.replay.begin_live();
        lab.training_sample = training.live_sample(6, false);
        assert!(super::super::ui::watch_text(&lab, 47)
            .contains("Проверка на новых трассах · поколение 2"));

        for line in [
            r#"{"type":"live_attempt","ordinal":6,"tape":"attempts/attempt-00000006.live.rtsr","label":"Овраг","tick":339,"end_hash":42,"stage":"pycma_intact","step":2,"split":"HOLDOUT"}"#,
            r#"{"type":"attempt","tape":"attempts/attempt-00000006.rtsr","label":"Овраг · 19.500","stage":"pycma_intact","generation":2,"kind":"walking-attempt","ordinal":6,"split":"HOLDOUT","score":19.5,"sha256":"old"}"#,
            r#"{"type":"stage","stage":"pycma_damaged","label":"Следующий этап","total":3}"#,
            r#"{"type":"metric","stage":"pycma_damaged","step":1,"values":{"champion":25.0}}"#,
            r#"{"type":"attempt","tape":"attempts/attempt-00000007.rtsr","label":"Лестница · 20.000","stage":"pycma_damaged","generation":1,"kind":"walking-attempt","ordinal":7,"score":20.0,"sha256":"new"}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        let recorded = training.battle_sample(0, false).unwrap();
        assert_eq!(recorded.label, "Овраг");
        assert!(recorded.context.ends_with("Балл трассы 19.500"));

        training.advance_battle_watch(&mut lab, false);
        assert!(lab.training_sample.as_ref().unwrap().live());
        let attempt_text = super::super::ui::watch_text(&lab, 47);
        assert!(attempt_text.starts_with(
            "Проверка на новых трассах · поколение 2 · Балл трассы 19.500"));
        assert!(!attempt_text.contains("20.000"));
        assert!(super::super::ui::watch_text(&lab, 49)
            .starts_with("Прогон · Эволюционный отбор при повреждениях · Лидер отбора 25.000"));
    }

    #[test]
    fn rl_live_button_can_follow_recordings_between_broadcasts() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("rl-live".into());
        training.selected.activity = data::Activity::Recent;
        for line in [
            r#"{"type":"stage","stage":"rl_walk","label":"Обучение","total":12}"#,
            r#"{"type":"live_attempt","ordinal":1,"tape":"attempts/attempt-00000001.live.rtsr","label":"Овраг","tick":8,"stage":"rl_walk","step":1,"commands":[],"walking_goal":[544,336],"walking_progress":{"elapsed":0,"remaining":400}}"#,
            r#"{"type":"live_attempt","ordinal":1,"tape":"attempts/attempt-00000001.live.rtsr","label":"Овраг","tick":20,"stage":"rl_walk","step":1,"commands":[12],"reward":0.04,"walking_progress":{"elapsed":12,"remaining":391.5}}"#,
            r#"{"type":"live_attempt","ordinal":1,"tape":"attempts/attempt-00000001.live.rtsr","label":"Овраг","tick":30,"stage":"rl_walk","step":1,"commands":[13]}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        assert_eq!(training.selected.live_attempts[&1].tick, 20);
        let live = training.live_entry().unwrap();
        assert_eq!(live.live, Some(1));
        assert_eq!(live.walking_goal, Some([544, 336]));
        assert_eq!(view::live_hint(&training, live.live, true), "В эфире · попытка 1");
        assert_eq!(view::walking_live_metric(&training.selected).as_deref(),
            Some("Тренер · попытка 1\nОвраг\nТик 12 · до цели 392 вокс. · Награда +0.040"));
        training.selected.activity = data::Activity::Stale;
        assert!(view::walking_live_metric(&training.selected).is_none());
        training.selected.activity = data::Activity::Recent;
        for line in [
            r#"{"type":"live_attempt","ordinal":1,"tape":"attempts/attempt-00000001.live.rtsr","label":"Овраг","tick":32,"stage":"rl_walk","step":1,"commands":[12,15],"end_hash":42}"#,
            r#"{"type":"attempt","tape":"attempts/attempt-00000001.rtsr","label":"Овраг","stage":"rl_walk","generation":1,"kind":"walking-attempt","ordinal":1,"score":1.0,"sha256":"old","walking_goal":[544,336]}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        let waiting = training.live_entry().unwrap();
        assert!(waiting.follow && waiting.reinforcement && !waiting.live());
        assert_eq!(waiting.walking_goal, live.walking_goal);
        assert!(view::walking_live_metric(&training.selected).is_none());
        assert_eq!(attempt_ordinal(&waiting.path), Some(1));
        let mut lab = Laboratory::new(false);
        lab.training_open = true;
        lab.open_training_replay(Replay::default(), Some(waiting)).unwrap();
        assert!(lab.training_open && lab.training_watch.show_metrics);
        assert!(lab.training_watch.show_supports);
        training.selected.add(serde_json::from_str(
            r#"{"type":"live_attempt","ordinal":6,"tape":"attempts/attempt-00000006.live.rtsr","label":"Валуны","tick":8,"stage":"rl_walk","step":6,"commands":[]}"#,
        ).unwrap());
        assert_eq!(training.live_entry().unwrap().live, Some(6));
    }

    #[test]
    fn supervised_contact_watch_waits_through_label_collection_and_fitting() {
        for (profile, algorithm) in [
            ("contact-check", "supervised-contact-gain"),
            ("quick", "learned-contact-breadth"),
        ] {
            check_contact_fit_broadcast(profile, algorithm);
        }
    }

    fn check_contact_fit_broadcast(profile: &str, algorithm: &str) {
        let mut training = Training::new(TextFont::default());
        training.reset_view("contact-training".into());
        training.selected.activity = data::Activity::Recent;
        training.selected.caught_up = true;
        training.selected.manifest = Some(serde_json::from_value(serde_json::json!({
            "schema": 1, "trainer": "battle", "profile": profile, "started_at": "",
            "seed": 1, "threads": 1, "python": "test",
            "parameters": {"algorithm": algorithm, "watch_seeds": []}
        })).unwrap());
        let push = |training: &mut Training, line: &str| training.selected.add(serde_json::from_str(line).unwrap());
        push(&mut training, r#"{"type":"stage","stage":"oracle","label":"Сбор","total":36}"#);
        assert!(training.action(Action::BattleLive).is_err());
        training.selected.manifest.as_mut().unwrap().parameters.watch_seeds.push(2);
        assert!(training.contact_can_queue() && !training.contact_can_follow());
        training.action(Action::BattleLive).unwrap();
        assert!(training.auto_watch && !training.open_first_attempt().unwrap());
        assert_eq!(view::live_hint(&training, None, false), "Проверочный бой откроется после подбора весов.");

        push(&mut training, r#"{"type":"stage","stage":"target_pairs","label":"Подбор","total":3}"#);
        assert!(training.auto_watch && !training.open_first_attempt().unwrap());
        assert!(training.pending_replay.is_none());
        push(&mut training, r#"{"type":"stage","stage":"seeded_verify","label":"Проверка","total":4,"preview":"live"}"#);
        assert!(training.contact_can_follow());
        assert!(training.auto_watch && !training.open_first_attempt().unwrap());
        push(&mut training, r#"{"type":"live_battle","ordinal":1,"label":"Танки 10×10","tick":160,"stage":"seeded_verify","step":0}"#);
        assert!(training.open_first_attempt().unwrap());
        assert!(matches!(training.pending_replay.take(), Some(ReplaySource::Battle(sample)) if sample.live == Some(1)));
    }

    #[test]
    fn contact_check_can_wait_for_first_battle_and_open_a_sealed_result() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("contact-stream".into());
        training.selected.activity = data::Activity::Recent;
        training.selected.manifest = Some(serde_json::from_str(
            r#"{"schema":1,"trainer":"battle","profile":"contact-check","started_at":"","seed":1,"threads":1,"python":"test"}"#,
        ).unwrap());
        let push = |training: &mut Training, line: &str| training.selected.add(serde_json::from_str(line).unwrap());
        push(&mut training, r#"{"type":"stage","stage":"seeded_verify","label":"Проверка","total":4,"preview":"live"}"#);
        assert!(training.contact_can_follow());
        assert!(training.live_entry().is_none());
        training.action(Action::BattleLive).unwrap();
        assert!(training.auto_watch && !training.open_first_attempt().unwrap());
        assert_eq!(view::live_hint(&training, None, false), "Откроем бой, как только появятся кадры.");
        training.action(Action::BattleLive).unwrap();
        assert!(!training.auto_watch);
        training.action(Action::BattleLive).unwrap();

        push(&mut training, r#"{"type":"live_battle","ordinal":1,"label":"Перекрёсток","tick":180,"end_hash":42,"stage":"seeded_verify","step":0}"#);
        push(&mut training, r#"{"type":"attempt","tape":"battle-attempts/attempt-00000001.control.rtsr","label":"Исходный приказ","stage":"seeded_verify","generation":0,"kind":"battle-attempt","candidate":"stock","sha256":"old"}"#);
        assert!(!training.open_first_attempt().unwrap());
        push(&mut training, r#"{"type":"attempt","tape":"battle-attempts/attempt-00000001.rtsr","label":"Модель","stage":"seeded_verify","generation":0,"kind":"battle-attempt","ordinal":1,"candidate":"candidate","sha256":"new"}"#);
        let recording = training.live_entry().unwrap();
        assert!(!recording.live() && recording.follow);
        assert!(training.open_first_attempt().unwrap());
        assert!(matches!(training.pending_replay.take(), Some(ReplaySource::Battle(sample)) if sample == recording));
        training.auto_watch = false;

        push(&mut training, r#"{"type":"live_battle","ordinal":2,"label":"Гребень","tick":80,"stage":"seeded_verify","step":0}"#);
        assert_eq!(training.live_entry().unwrap().live, Some(2));
        push(&mut training, r#"{"type":"status","status":"complete","message":"Готово"}"#);
        assert!(!training.contact_can_follow());
        let last = training.live_entry().unwrap();
        assert!(!last.follow && last.path == recording.path);
        assert_eq!(view::live_hint(&training, None, true), "Доступна запись последнего боя.");
    }

    #[test]
    fn external_selection_stays_in_the_workspace_and_battle_watch_survives_between_broadcasts() {
        let mut training = Training::new(TextFont::default());
        training.campaigns_open = true;
        training.campaigns.push(campaign::Campaign {
            id: "external-ppo".into(),
            path: "external-ppo".into(),
            goal: "Тактика".into(),
            status: "Активна",
        });
        training.action(Action::CampaignSelect(0)).unwrap();
        assert_eq!(training.watch_campaign.as_deref(), Some("external-ppo"));
        assert!(!training.auto_watch);
        assert!(!training.open_first_attempt().unwrap());
        training.reset_view("external-ppo/nodes/node_0/workspace/ml-run".into());
        training.selected.activity = data::Activity::Recent;
        training.selected.manifest = Some(serde_json::from_str(concat!(
            r#"{"schema":1,"trainer":"battle","profile":"self-play","started_at":"","seed":1,"threads":2,"python":"test","#,
            r#""parameters":{"algorithm":"PPO","decision_ticks":80}}"#,
        )).unwrap());
        for line in [
            r#"{"type":"stage","stage":"rl_battle","label":"Тактика","total":8}"#,
            r#"{"type":"live_battle","ordinal":1,"tape":"battle-attempts/attempt-00000001.live.rtsr","label":"Танки 10×10","tick":320,"stage":"rl_battle","step":1,"end_hash":42}"#,
            r#"{"type":"attempt","tape":"battle-attempts/attempt-00000001.rtsr","label":"Танки 10×10","stage":"rl_battle","generation":1,"kind":"battle-attempt","ordinal":1,"sha256":"old"}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        assert_eq!(view::active_stage_title(&training, "rl_battle"), "PPO · Выбор тактики каждые 80 тиков");
        assert_eq!(view::live_hint(&training, None, true), "Между эфирами доступна последняя запись.");
        let recorded = training.live_entry().unwrap();
        assert!(recorded.follow && recorded.reinforcement && !recorded.live());
        assert!(!training.open_first_attempt().unwrap());
        training.action(Action::BattleLive).unwrap();
        assert!(matches!(training.pending_replay.take(), Some(ReplaySource::Battle(sample)) if sample == recorded));
        assert!(training.campaign_visible() && !training.details_visible());
        training.selected.add(serde_json::from_str(
            r#"{"type":"live_battle","ordinal":6,"tape":"battle-attempts/attempt-00000006.live.rtsr","label":"Танки 10×10","tick":80,"stage":"rl_battle","step":2}"#,
        ).unwrap());
        assert_eq!(training.live_entry().unwrap().live, Some(6));
        let mut lab = Laboratory::new(false);
        lab.training_sample = Some(recorded.clone());
        training.history_open = false;
        training.campaigns_open = false;
        training.chart_step = Some(1);
        training.action(Action::Tab(Tab::Campaign)).unwrap();
        assert!(training.tab == Tab::Campaign && training.details_visible() && training.campaign_visible());
        assert!(!training.runs_visible());
        assert!(lab.training_sample.as_ref() == Some(&recorded));
        assert!(training.pending_replay.is_none());
        training.action(Action::Tab(Tab::Curves)).unwrap();
        assert!(!training.campaign_visible());
        assert_eq!(training.chart_step, Some(1));
        lab.training_sample_done = Some(Instant::now() - Duration::from_secs(2));
        training.advance_battle_watch(&mut lab, false);
        let load = training.replay_load.as_mut().unwrap();
        assert!(load.origin == ReplayLoadOrigin::Autoplay);
        let (sender, receiver) = mpsc::channel();
        sender.send(Ok(Replay::default())).unwrap();
        *load.receiver.get_mut().unwrap() = receiver;
        training.advance_battle_watch(&mut lab, false);
        assert_eq!(lab.training_sample.as_ref().and_then(|sample| sample.live), Some(6));
        training.selected.add(serde_json::from_str(
            r#"{"type":"stage","stage":"seeded_verify","label":"Проверка","total":4}"#,
        ).unwrap());
        assert!(training.live_entry().is_none());
    }

    #[test]
    fn rolling_battle_live_follows_the_latest_bout_and_respects_pause() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("rolling-battle-run".into());
        training.selected.activity = data::Activity::Recent;
        training.selected.manifest = Some(serde_json::from_str(concat!(
            r#"{"schema":1,"trainer":"battle","profile":"self-play","started_at":"","seed":1,"threads":2,"python":"test","#,
            r#""parameters":{"algorithm":"PPO","decision_ticks":80,"continuous_live":true}}"#,
        )).unwrap());
        for line in [
            r#"{"type":"stage","stage":"rl_battle","label":"Тактика","total":8}"#,
            r#"{"type":"live_battle","ordinal":1,"tape":"battle-attempts/attempt-00000001.live.rtsr","label":"Танки","tick":320,"stage":"rl_battle","step":1}"#,
            r#"{"type":"live_battle","ordinal":2,"tape":"battle-live/attempt-00000002.live.rtsr","label":"Переправа","tick":80,"stage":"rl_battle","step":1}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        let mut lab = Laboratory::new(false);
        lab.training_sample = training.live_sample(1, true);
        lab.replay.playing = true;
        training.advance_battle_watch(&mut lab, true);
        assert!(training.replay_load.is_none());
        training.advance_battle_watch(&mut lab, false);
        let load = training.replay_load.as_mut().unwrap();
        assert!(load.origin == ReplayLoadOrigin::Autoplay);
        let (sender, receiver) = mpsc::channel();
        sender.send(Ok(Replay::default())).unwrap();
        *load.receiver.get_mut().unwrap() = receiver;
        training.selected.add(serde_json::from_str(
            r#"{"type":"live_battle","ordinal":2,"tape":"battle-live/attempt-00000002.live.rtsr","label":"Переправа","tick":160,"stage":"rl_battle","step":1,"end_hash":42,"tactical_decisions":[[0,0,5000]]}"#,
        ).unwrap());
        assert!(training.current_live_sample().is_none());
        training.advance_battle_watch(&mut lab, false);
        let opened = lab.training_sample.unwrap();
        assert_eq!(opened.live, Some(2));
        assert_eq!(opened.tactical_decisions.len(), 1);
    }

    #[test]
    fn rolling_walking_live_reframes_the_locked_support_camera_on_the_next_course() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("rolling-walking-run".into());
        training.selected.activity = data::Activity::Recent;
        for line in [
            r#"{"type":"stage","stage":"rl_walk","label":"Ходьба","total":8,"preview":"live","continuous_live":true}"#,
            r#"{"type":"live_attempt","ordinal":2,"tape":"walking-live/attempt-00000002.live.rtsr","label":"Овраг","tick":32,"stage":"rl_walk","step":2,"commands":[12,15]}"#,
            r#"{"type":"live_attempt","ordinal":3,"tape":"walking-live/attempt-00000003.live.rtsr","label":"Валуны","tick":20,"stage":"rl_walk","step":3,"commands":[12]}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        let mut lab = Laboratory::new(false);
        lab.training_sample = training.live_sample(2, true);
        lab.replay.playing = true;
        lab.training_watch.show_supports = true;
        lab.training_watch.support_camera_locked = true;
        lab.training_watch.support_camera = Some((Transform::default(), 1.));
        lab.training_watch.support_leg = Some(2);
        training.advance_battle_watch(&mut lab, true);
        assert!(training.replay_load.is_none());
        training.advance_battle_watch(&mut lab, false);
        let load = training.replay_load.as_mut().unwrap();
        assert!(load.origin == ReplayLoadOrigin::Autoplay);
        let (sender, receiver) = mpsc::channel();
        sender.send(Ok(Replay::default())).unwrap();
        *load.receiver.get_mut().unwrap() = receiver;
        training.selected.add(serde_json::from_str(
            r#"{"type":"live_attempt","ordinal":3,"tape":"walking-live/attempt-00000003.live.rtsr","label":"Валуны","tick":32,"stage":"rl_walk","step":3,"commands":[12,15],"end_hash":42}"#,
        ).unwrap());
        assert!(training.current_live_sample().is_none());
        assert_eq!(training.live_entry().unwrap().live, Some(3));
        assert_eq!(view::live_hint(&training, None, true), "Следующая попытка откроется автоматически.");
        training.advance_battle_watch(&mut lab, false);
        assert_eq!(lab.training_sample.unwrap().live, Some(3));
        assert!(lab.training_watch.show_supports && lab.training_watch.support_camera_locked);
        assert!(lab.training_watch.support_camera.is_none() && lab.training_watch.support_leg.is_none());
        training.selected.add(serde_json::from_str(
            r#"{"type":"stage","stage":"rl_verify","label":"Проверка","total":4}"#,
        ).unwrap());
        assert!(training.live_entry().is_none());
    }

    #[test]
    fn walking_verification_switches_the_live_context_without_reusing_training_telemetry() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("walking-verification-live".into());
        training.selected.activity = data::Activity::Recent;
        training.selected.manifest = Some(serde_json::from_str(
            r#"{"schema":1,"trainer":"walking","profile":"quick","started_at":"","seed":1,"threads":1,"python":"fixture","parameters":{"learning_method":"start-route"}}"#,
        ).unwrap());
        for line in [
            r#"{"type":"stage","stage":"rl_walk","label":"Обучение","total":2,"preview":"live","continuous_live":true}"#,
            r#"{"type":"metric","stage":"rl_walk","step":1,"values":{"reward":1.0}}"#,
            r#"{"type":"live_attempt","ordinal":2,"label":"Уступы","tick":8,"stage":"rl_walk","step":2,"commands":[]}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        assert_eq!(training.live_entry().unwrap().context, "Обучение выбора маршрута · попытка 2");
        assert!(view::latest_metric(&training.selected).starts_with("Обучение выбора маршрута"));
        training.selected.add(serde_json::from_str(
            r#"{"type":"stage","stage":"rl_verify","label":"Проверка","total":4,"preview":"live","continuous_live":true}"#,
        ).unwrap());
        assert!(training.live_entry().is_none());
        assert!(view::walking_live_metric(&training.selected).is_none());
        for line in [
            r#"{"type":"live_attempt","ordinal":3,"label":"Обычные правила · Уступы","tick":20,"stage":"rl_verify","step":1,"commands":[12],"walking_progress":{"elapsed":12,"remaining":400}}"#,
            r#"{"type":"live_attempt","ordinal":3,"label":"Обычные правила · Уступы","tick":32,"stage":"rl_walk","step":3,"commands":[12,15]}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        assert_eq!(training.selected.live_attempts[&3].tick, 20);
        let sample = training.live_entry().unwrap();
        assert!(sample.walking && sample.verification);
        assert_eq!(sample.context, "Проверка на новых трассах · трасса 1");
        assert_eq!(view::live_hint(&training, sample.live, true), "В эфире · проверка трассы 1");
        assert!(view::walking_live_metric(&training.selected).unwrap()
            .starts_with("Проверка · трасса 1\nОбычные правила · Уступы"));
        assert_eq!(view::live_hint(&training, None, true), "Следующий проверочный проход откроется автоматически.");
    }

    #[test]
    fn walking_decision_annotations_follow_playback_and_keep_the_published_prefix() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("rl-decisions".into());
        for line in [
            r#"{"type":"live_attempt","ordinal":1,"label":"Овраг","tick":44,"stage":"rl_walk","walking_decisions":[[0,"starting"],[12,"progress"],[24,"exploration"]]}"#,
            r#"{"type":"live_attempt","ordinal":1,"label":"Овраг","tick":68,"stage":"rl_walk","walking_decisions":[[0,"starting"],[12,"progress"],[24,"learned"]]}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        let mut lab = Laboratory::new(false);
        lab.training_sample = training.live_sample(1, false);
        training.advance_battle_watch(&mut lab, false);
        assert!(lab.training_watch.walking_reason(0).is_none());
        assert_eq!(lab.training_watch.walking_reason(24), Some("Продвигается к цели"));
        assert_eq!(lab.training_watch.walking_reason(25), Some("Учебная проба действия"));
        training.selected.add(serde_json::from_str(
            r#"{"type":"attempt","tape":"holdout.rtsr","label":"Овраг","stage":"rl_verify","generation":0,"kind":"walking-check","sha256":"test","walking_decisions":[[0,"rules"],[12,"rules"]]}"#,
        ).unwrap());
        let recorded = training.battle_sample(0, false).unwrap();
        lab.open_training_replay(Replay::default(), Some(recorded)).unwrap();
        training.advance_battle_watch(&mut lab, false);
        assert_eq!(lab.training_watch.walking_reason(13), Some("Ведут обычные правила"));
    }

    #[test]
    fn reinforcement_graph_follows_training_then_shows_paired_finish_counts() {
        use bevy::ecs::system::RunSystemOnce;
        let mut training = Training::new(TextFont::default());
        training.reset_view("rl-graph".into());
        let mut add = |line: &str| training.selected.add(serde_json::from_str(line).unwrap());
        add(r#"{"type":"stage","stage":"rl_walk","label":"Обучение","total":24}"#);
        add(r#"{"type":"metric","stage":"rl_walk","step":3,"values":{"finish_rate":0,"reward":-0.8}}"#);
        assert_eq!(view::metric_names(&training.selected.stages[view::plot_stage(&training).unwrap()])[0], "reward");

        training.selected.add(serde_json::from_str(
            r#"{"type":"stage","stage":"rl_verify","label":"Проверка","total":16}"#,
        ).unwrap());
        let current = view::plot_stage(&training).unwrap();
        assert_eq!(training.selected.stages[current].id, "rl_verify");
        assert_eq!(view::card_metric(&training).unwrap(), "Модель и правила проходят первую трассу");

        for line in [
            r#"{"type":"metric","stage":"rl_verify","step":3,"values":{"finish_rate":66.66666666666667,"baseline_finish_rate":33.333333333333336}}"#,
            r#"{"type":"attempt","tape":"course-checks/2-candidate.rtsr","label":"Модель · Лесные холмы","stage":"rl_verify","generation":0,"kind":"walking-check","candidate":"candidate","course":2,"sha256":"test"}"#,
            r#"{"type":"attempt","tape":"course-checks/2-rules.rtsr","label":"Правила · Лесные холмы","stage":"rl_verify","generation":0,"kind":"walking-check","candidate":"rules","course":2,"sha256":"test"}"#,
            r#"{"type":"status","status":"complete","message":"Проверка закончена"}"#,
        ] {
            training.selected.add(serde_json::from_str(line).unwrap());
        }
        assert_eq!(view::metric_names(&training.selected.stages[current]), ["finish_rate"]);
        let counts = "Финиши · модель 2/3 · правила 1/3";
        assert_eq!(view::card_metric(&training).unwrap(), counts);
        assert_eq!(view::latest_metric(&training.selected), counts);
        training.details_open = true;
        let mut world = World::new();
        world.run_system_once(move |mut commands: Commands| {
            commands.spawn_empty().with_children(|p| {
                assert!(view::draw_details(p, &training, 0.).is_some());
            });
        }).unwrap();
        let mut actions = world.query::<&Action>();
        assert!(actions.iter(&world).any(|action| matches!(action, Action::BattleSample(0))));
        assert!(actions.iter(&world).any(|action| matches!(action, Action::BattleSample(1))));
        let mut labels = world.query::<&Text>();
        assert!(labels.iter(&world).any(|text| text.0 == "Модель · 2/3"));
        assert!(labels.iter(&world).any(|text| text.0 == "Обычные правила · 1/3"));
    }

    #[test]
    fn metric_drawer_and_left_disclosures_can_stay_open_together() {
        let mut training = Training::new(TextFont::default());
        training.action(Action::Settings(true)).unwrap();
        training.action(Action::Details(true)).unwrap();
        assert!(training.settings && training.details_visible());
        training.action(Action::History(true)).unwrap();
        assert!(training.runs_visible() && training.details_visible());
        assert!(!training.settings);
        training.action(Action::Details(false)).unwrap();
        assert!(training.runs_visible());
    }

    #[test]
    fn viewer_shows_metrics_and_supports_without_replacing_the_recording() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("observed-run".into());
        training.selected.activity = data::Activity::Recent;
        training.selected.add(serde_json::from_str(
            r#"{"type":"metric","stage":"league","step":3,"values":{"population_best":0.72}}"#,
        ).unwrap());
        training.selected.artifacts.push((
            "walking.rtsr".into(), "Ходьба".into(), "league".into(), 3, "walking-attempt".into(),
        ));
        let mut lab = Laboratory::new(false);
        let sample = training.battle_sample(0, false).unwrap();
        lab.training_sample = Some(sample.clone());
        lab.training_watch.has_supports = true;

        lab.training_watch.command = Some(WatchAction::Metrics);
        training.advance_battle_watch(&mut lab, false);
        assert!(lab.training_open && training.details_visible());
        assert!(training.tab == Tab::Curves);
        assert!(lab.training_watch.metric.contains("0.720"));
        assert!(lab.training_watch.live_run);

        lab.training_watch.command = Some(WatchAction::Supports);
        training.advance_battle_watch(&mut lab, false);
        assert!(lab.training_watch.show_supports);
        lab.training_watch.command = Some(WatchAction::SupportCamera);
        training.advance_battle_watch(&mut lab, false);
        assert!(lab.training_watch.support_camera_locked);
        lab.training_watch.command = Some(WatchAction::Supports);
        training.advance_battle_watch(&mut lab, false);
        assert!(!lab.training_watch.support_camera_locked);
        lab.training_watch.command = Some(WatchAction::Supports);
        training.advance_battle_watch(&mut lab, false);
        assert_eq!(lab.training_sample, Some(sample));

        lab.training_watch.command = Some(WatchAction::Metrics);
        training.advance_battle_watch(&mut lab, false);
        assert!(lab.training_open && !training.details_visible());
        assert!(lab.training_watch.show_supports);
    }

    #[test]
    fn cadence_jumps_to_live_edge_and_autoplay_skips_a_missing_tape() {
        let mut training = Training::new(TextFont::default());
        training.reset_view("nonexistent-run".into());
        for ordinal in 1..=30 {
            training.selected.artifacts.push((
                format!("attempt-{ordinal:08}.rtsr").into(),
                format!("Попытка {ordinal}"),
                "league".into(),
                1,
                "battle-attempt".into(),
            ));
        }
        training.selected.artifacts.push((
            "leader.rtsr".into(),
            "Лидер".into(),
            "league".into(),
            1,
            "battle-preview".into(),
        ));
        assert_eq!(training.cadence_indexes(WatchCadence::All).count(), 31);
        assert_eq!(
            training
                .cadence_indexes(WatchCadence::Every(10))
                .collect::<Vec<_>>(),
            [0, 9, 19, 29, 30]
        );
        assert_eq!(
            training
                .cadence_indexes(WatchCadence::Leaders)
                .collect::<Vec<_>>(),
            [30]
        );
        let mut lab = Laboratory::new(false);
        lab.training_sample = training.battle_sample(0, true);
        lab.training_watch.cadence = Some(WatchCadence::Every(10));
        assert_eq!(
            training.live_target(Some(0), &lab.training_watch),
            Some((30, 3))
        );
        lab.training_sample_done = Some(Instant::now() - Duration::from_secs(2));
        training.advance_battle_watch(&mut lab, false);
        let deadline = Instant::now() + Duration::from_secs(3);
        while lab.training_watch.failures == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            training.advance_battle_watch(&mut lab, false);
        }
        assert_eq!(lab.training_watch.failures, 1);
        assert!(lab.training_watch.skipped_bad.contains(&30));
        assert!(lab.training_sample.as_ref().unwrap().follow);
        assert_eq!(
            training.live_target(Some(0), &lab.training_watch),
            Some((29, 2))
        );
        training.advance_battle_watch(&mut lab, false);
        let (sender, receiver) = mpsc::channel();
        sender.send(Ok(Replay::default())).unwrap();
        *training
            .replay_load
            .as_mut()
            .unwrap()
            .receiver
            .get_mut()
            .unwrap() = receiver;
        training.advance_battle_watch(&mut lab, false);
        assert_eq!(lab.training_sample.as_ref().unwrap().index, 29);
        assert_eq!(lab.training_watch.skipped, 2);
    }

    #[test]
    fn live_watch_skips_verified_files_with_bad_final_state_and_pauses_after_three() {
        use super::super::finish_replay_tick;

        let run = std::env::temp_dir().join(format!("rts-watch-final-hash-{}", std::process::id()));
        fs::create_dir_all(&run).unwrap();
        let mut layout = super::super::Definition::stock().layout;
        layout.size = [128, 128, 128];
        layout.clear_min = [1, 1];
        layout.clear_max = [127, 127];
        layout.gun = [40, 24, 64];
        layout.gun_point = true;
        layout.target = [64, 16, 64];
        let mut sim = sim_core::blast::BlastRange::with_layout(crate::config(false, false), layout.clone()).unwrap();
        sim.set_physics_workers(1);
        sim.set_navigation_workers(1);
        let mut app = crate::panel::hud::tests::app_with_scene(sim, crate::Workshop::new(Some(layout), false));
        let mut scene = app.world_mut().resource_mut::<crate::Scene>();
        let mut recorder = Replay::default();
        recorder.start(&mut scene.sim).unwrap();
        scene.sim.step();
        recorder.stop(&mut scene.sim).unwrap();
        let mut tape = recorder.tape.take().unwrap();
        let good = tape.encode();
        std::sync::Arc::get_mut(&mut tape).unwrap().end_hash ^= 1;
        let bad = tape.encode();

        let mut training = Training::new(TextFont::default());
        training.reset_view(run.clone());
        let mut lab = Laboratory::new(false);
        let publish = |training: &mut Training, index: usize, bytes: &[u8]| {
            let path = format!("attempt-{:08}.rtsr", index + 1);
            fs::write(run.join(&path), bytes).unwrap();
            training.selected.artifacts.push((
                path.into(), format!("Попытка {}", index + 1), "league".into(), 1, "battle-attempt".into(),
            ));
        };
        let wait_for = |training: &mut Training, lab: &mut Laboratory, index| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while lab.training_sample.as_ref().unwrap().index != index {
                assert!(Instant::now() < deadline, "next replay was not opened: {}", lab.training_watch.error);
                training.advance_battle_watch(lab, false);
                std::thread::sleep(Duration::from_millis(5));
            }
        };

        publish(&mut training, 0, &bad);
        let first = training.battle_sample(0, true).unwrap();
        let prepared = ReplaySource::Battle(first.clone()).prepare(TrainingStart::First).unwrap();
        lab.open_training_replay(prepared, Some(first)).unwrap();
        for index in 0..3 {
            if index != 0 {
                publish(&mut training, index, &bad);
                wait_for(&mut training, &mut lab, index);
            }
            scene.sim = lab.replay.advance().unwrap().unwrap().0;
            lab.replay.play(&scene.sim).unwrap();
            training.advance_battle_watch(&mut lab, false);
            scene.sim.step();
            assert!(finish_replay_tick(&mut lab, &mut scene));
            assert!(lab.training_watch.error.starts_with("Состояние последнего тика не совпало с записью"));
            assert!(lab.training_watch.error.contains("откройте её в исходной сборке"));
            assert_eq!(lab.training_watch.failures, index + 1);
            assert_eq!(lab.training_sample.as_ref().unwrap().follow, index < 2);
            assert!(lab.training_sample_done.is_none());
        }

        publish(&mut training, 3, &good);
        training.advance_battle_watch(&mut lab, false);
        assert!(training.replay_load.is_none());
        assert!(lab.training_watch.error.contains(WATCH_FAILURE_LIMIT));
        lab.training_watch.command = Some(WatchAction::Follow);
        wait_for(&mut training, &mut lab, 3);
        scene.sim = lab.replay.advance().unwrap().unwrap().0;
        lab.replay.play(&scene.sim).unwrap();
        scene.sim.step();
        assert!(finish_replay_tick(&mut lab, &mut scene));
        assert!(lab.training_sample_done.is_some());
        assert!(lab.training_sample.as_ref().unwrap().follow);
        assert_eq!(lab.training_watch.failures, 0);
        fs::remove_dir_all(run).unwrap();
    }

    #[test]
    fn looplab_follow_holds_the_final_frame_and_skips_a_bad_check() {
        let directory = std::env::temp_dir().join(format!("rts-looplab-check-{}", std::process::id()));
        let node = directory.join("nodes/node_0");
        let run = node.join("ml-run");
        fs::create_dir_all(&run).unwrap();
        fs::write(node.join("bad.rtsr"), b"broken replay").unwrap();
        fs::write(node.join("good.rtsr"), b"loader reply supplied by test").unwrap();
        fs::write(node.join("backup.rtsr"), b"loader reply supplied by test").unwrap();
        fs::write(node.join("looplab-artifacts.json"), br#"{
            "schema":1,"artifacts":[
                {"format":"rts-vox/rtslab01","kind":"replay","label":"First","path":"bad.rtsr"},
                {"format":"rts-vox/rtslab01","kind":"replay","label":"Second","path":"good.rtsr"},
                {"format":"rts-vox/rtslab01","kind":"replay","label":"Third","path":"backup.rtsr"}
            ]
        }"#).unwrap();
        fs::write(directory.join("events.jsonl"), concat!(
            "{\"type\":\"node_evaluated\",\"data\":{\"node_id\":0,\"generation\":0,\"metric\":1}}\n",
            "{\"type\":\"run_finished\",\"data\":{}}\n",
        )).unwrap();
        let item = campaign::Campaign {
            id: "fixture".into(),
            path: directory.clone(),
            goal: String::new(),
            status: "Завершена",
        };
        let mut training = Training::new(TextFont::default());
        training.reset_view(run);
        training.watch_campaign = Some(item.id.clone());
        training.watch_node = Some(campaign::NodeAttempt { node: 0, attempt: 0 });
        training.campaign_id = Some(item.id.clone());
        training.campaign_details = Some(campaign::History::default().scan(&item, 0));
        training.campaigns = vec![item];
        training.auto_watch = true;
        assert!(!training.open_first_attempt().unwrap());
        assert!(training.auto_watch);
        training.selected.caught_up = true;
        assert!(training.open_first_attempt().unwrap());
        assert!(matches!(training.pending_replay.take(), Some(ReplaySource::Campaign(check, true))
            if check.relative_path() == Path::new("bad.rtsr")));
        training.auto_watch = false;
        training.selected.add(serde_json::from_str(
            r#"{"type":"artifact","kind":"battle-attempt","path":"attempt-00000001.rtsr","label":"Attempt","stage":"league","step":1}"#
        ).unwrap());
        let mut lab = Laboratory::new(true);
        lab.training_sample = training.battle_sample(0, true);
        assert!(lab.training_sample.is_some());
        lab.training_sample_done = Some(Instant::now());
        training.advance_battle_watch(&mut lab, false);
        assert!(training.replay_load.is_none());

        lab.training_sample_done = Some(Instant::now() - Duration::from_secs(2));
        let reply = |training: &mut Training, file: &Path, result| {
            let load = training.replay_load.as_mut().unwrap();
            assert!(load.origin == ReplayLoadOrigin::CampaignCheck);
            assert!(matches!(&load.recording, Some(ReplaySource::Campaign(check, true)) if check.relative_path() == file));
            let (sender, receiver) = mpsc::channel();
            sender.send(result).unwrap();
            *load.receiver.get_mut().unwrap() = receiver;
        };
        training.advance_battle_watch(&mut lab, false);
        reply(&mut training, Path::new("bad.rtsr"), Err("broken tape".into()));
        training.advance_battle_watch(&mut lab, false);
        assert!(lab.training_sample.as_ref().unwrap().follow);
        training.advance_battle_watch(&mut lab, false);
        reply(&mut training, Path::new("good.rtsr"), Ok(Replay::default()));
        training.advance_battle_watch(&mut lab, false);
        let sample = lab.training_sample.as_ref().unwrap();
        assert!(sample.archived() && sample.follow);
        assert_eq!(sample.campaign.as_ref().unwrap().node, 0);

        lab.report_playback_failure("Состояние последнего тика не совпало с записью".into());
        assert!(lab.training_sample.as_ref().unwrap().follow);
        assert_eq!(lab.training_watch.failures, 2);
        training.advance_battle_watch(&mut lab, false);
        reply(&mut training, Path::new("backup.rtsr"), Ok(Replay::default()));
        training.advance_battle_watch(&mut lab, false);
        let next = lab.training_sample.as_ref().unwrap();
        assert_eq!(next.campaign.as_ref().unwrap().relative_path(), Path::new("backup.rtsr"));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn looplab_follow_switches_only_to_newer_numeric_nodes() {
        let root = std::env::temp_dir().join(format!("rts-looplab-nodes-{}", std::process::id()));
        let campaign_dir = root.join("campaign");
        let mut training = Training::new(TextFont::default());
        training.watch_campaign = Some("campaign".into());
        let make_node = |node| {
            let path = campaign_dir.join(format!("nodes/node_{node}/ml-run"));
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("run.json"), "{}").unwrap();
            path
        };
        let scan = || {
            let (number, path) = campaign::latest_run(&campaign_dir).unwrap();
            Scan {
                history: None,
                campaigns: None,
                campaign_details: None,
                watch_node: Some(("campaign".into(), number, path)),
                selected: None,
                pinned: None,
            }
        };
        for node in [0, 3, 10] {
            let path = make_node(node);
            assert!(training.apply_scan(scan()));
            assert_eq!(training.watch_node, Some(campaign::NodeAttempt { node, attempt: 0 }));
            assert_eq!(training.selected.path, path);
        }
        make_node(9);
        assert!(!training.apply_scan(scan()));
        assert_eq!(training.watch_node, Some(campaign::NodeAttempt { node: 10, attempt: 0 }));
        let current = training.selected.path.clone();
        let event = || serde_json::from_str(
            r#"{"type":"artifact","kind":"battle-attempt","path":"attempt-00000001.rtsr","label":"Attempt","stage":"league","step":1}"#
        ).unwrap();
        training.selected.add(event());
        let mut lab = Laboratory::new(true);
        lab.training_sample = training.battle_sample(0, true);
        lab.training_watch.target_run = (current.clone(), training.watch_node);
        lab.training_watch.skipped_bad.insert(0);
        lab.training_watch.failures = 1;
        lab.replay.playing = true;
        fs::write(current.join("looplab.json"), r#"{"node":10,"attempt":1}"#).unwrap();
        assert!(training.apply_scan(scan()));
        assert_eq!(training.selected.path, current);
        assert!(training.selected.artifacts.is_empty());
        training.selected.add(event());
        training.advance_battle_watch(&mut lab, false);
        assert!(training.replay_load.is_none());
        assert_eq!(lab.training_sample.as_ref().unwrap().attempt.unwrap().attempt, 0);
        assert_eq!(lab.training_watch.failures, 1);
        lab.replay.playing = false;
        lab.training_sample_done = Some(Instant::now() - Duration::from_secs(2));
        training.advance_battle_watch(&mut lab, false);
        assert!(lab.training_watch.skipped_bad.is_empty());
        let load = training.replay_load.take().unwrap();
        assert!(matches!(load.recording, Some(ReplaySource::Battle(sample))
            if sample.index == 0 && sample.attempt.unwrap().attempt == 1));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn training_number_input_validates_edits_and_reuses_the_preset_when_cleared() {
        let mut training = Training::new(TextFont::default());
        training.begin_number_edit(NumberField::Budget(2));
        training.number_edit.as_mut().unwrap().text = "3".into();
        assert!(training.commit_number_edit().is_err());
        assert!(training.number_edit.is_some());
        assert_eq!(training.budget[2], None);
        training.number_edit.as_mut().unwrap().text = "12".into();
        training.commit_number_edit().unwrap();
        assert_eq!(training.budget[2], Some(12));
        training.begin_number_edit(NumberField::Budget(2));
        training.number_edit.as_mut().unwrap().text.clear();
        training.commit_number_edit().unwrap();
        assert_eq!(training.budget[2], None);
    }

    #[test]
    fn optional_parameters_step_back_to_auto_and_prelaunch_rules_reject_invalid_combos() {
        let mut training = Training::new(TextFont::default());
        let battle = training
            .trainers
            .iter()
            .position(|trainer| trainer.id == "battle")
            .unwrap();
        training.action(Action::Trainer(battle)).unwrap();

        let seed_idx = training.trainers[battle]
            .options
            .iter()
            .position(|option| option.id == "arena_seed")
            .unwrap();
        let family_idx = training.trainers[battle]
            .options
            .iter()
            .position(|option| option.id == "arena_family")
            .unwrap();
        let deployment_idx = training.trainers[battle]
            .options
            .iter()
            .position(|option| option.id == "deployment")
            .unwrap();
        let fit_only_idx = training.trainers[battle]
            .options
            .iter()
            .position(|option| option.id == "fit_only")
            .unwrap();

        assert_eq!(training.parameter_display(seed_idx), "Авто");
        assert_eq!(training.parameter_can_adjust(seed_idx), (false, true));
        training.action(Action::Option(seed_idx, 1)).unwrap();
        assert_eq!(training.parameter_display(seed_idx), "0");
        assert_eq!(training.parameter_can_adjust(seed_idx), (true, true));
        training.action(Action::Option(seed_idx, 1)).unwrap();
        assert_eq!(training.parameter_display(seed_idx), "1");
        training.action(Action::Option(seed_idx, -1)).unwrap();
        assert_eq!(training.parameter_display(seed_idx), "0");
        training.action(Action::Option(seed_idx, -1)).unwrap();
        assert_eq!(training.parameter_display(seed_idx), "Авто");
        assert!(!training.options.contains_key("arena_seed"));

        assert_eq!(training.parameter_display(family_idx), "Авто");
        training.action(Action::Option(family_idx, 1)).unwrap();
        assert_eq!(training.parameter_display(family_idx), "ridge");
        assert!(training.validate_launch_rules().is_err());
        assert_eq!(training.parameter_can_adjust(family_idx), (true, true));
        training.action(Action::Option(family_idx, -1)).unwrap();
        assert_eq!(training.parameter_display(family_idx), "Авто");
        assert!(training.validate_launch_rules().is_ok());

        training.action(Action::Option(deployment_idx, 1)).unwrap();
        let err = training.validate_launch_rules().unwrap_err();
        assert!(err.contains("arena_seed"));
        training.action(Action::Option(seed_idx, 1)).unwrap();
        assert!(training.validate_launch_rules().is_ok());

        training.action(Action::Option(fit_only_idx, 1)).unwrap();
        let err = training.validate_launch_rules().unwrap_err();
        assert!(err.contains("ноль"));
        training.budget[1] = Some(0);
        assert!(training.validate_launch_rules().is_ok());
    }

    #[test]
    fn manifest_resolves_for_external_capture_runs_without_history_entry() {
        let dir = std::env::temp_dir().join(format!("rts-ml-direct-manifest-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("run.json"),
            r#"{"schema":1,"trainer":"battle","profile":"quick","started_at":"2026-12-01T12:00:00+00:00","seed":42,"threads":2,"python":"3"}"#,
        )
        .unwrap();
        fs::write(dir.join("model.ron"), "stub").unwrap();
        fs::write(
            dir.join("events.jsonl"),
            r#"{"type":"artifact","path":"model.ron","label":"Final","stage":"verify","step":1,"kind":"checkpoint"}
"#,
        )
        .unwrap();

        let mut training = Training::new(TextFont::default());
        assert!(training.history.is_empty());
        training.reset_view(dir.clone());
        let delta = data::read_delta(dir.clone(), training.selected.cursor, false, true);
        assert!(apply(&mut training.selected, delta, false));
        assert_eq!(training.trainer_for(&training.selected), Some("battle"));
        let checkpoint = training.battle_checkpoint(None).unwrap();
        assert_eq!(checkpoint.weights, dir.join("model.ron").canonicalize().unwrap());

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn walking_run_with_attempt_tape_opens_3d_replay_instead_of_gizmo_spatial() {
        let dir = std::env::temp_dir().join(format!("rts-ml-walk-attempt-{}", std::process::id()));
        fs::create_dir_all(dir.join("attempts")).unwrap();
        fs::write(
            dir.join("run.json"),
            r#"{"schema":1,"trainer":"walking","profile":"quick","started_at":"2026-12-03T12:00:00+00:00","seed":42,"threads":2,"python":"3","parameters":{"watch_every":10}}"#,
        )
        .unwrap();
        fs::write(dir.join("checkpoint-qat.ron"), "stub").unwrap();
        fs::write(dir.join("attempts/attempt-00000001.rtsr"), "stub").unwrap();
        fs::write(
            dir.join("events.jsonl"),
            concat!(
                r#"{"type":"artifact","path":"checkpoint-qat.ron","label":"До обучения","stage":"qat","step":0,"kind":"checkpoint"}"#,
                "\n",
                r#"{"type":"artifact","path":"attempts/attempt-00000001.rtsr","label":"intact_strider_hill_course · #1 · 12.500","stage":"pycma_intact","step":1,"kind":"walking-attempt"}"#,
                "\n"
            ),
        )
        .unwrap();

        let mut training = Training::new(TextFont::default());
        training.reset_view(dir.clone());
        let delta = data::read_delta(dir.clone(), training.selected.cursor, false, true);
        assert!(apply(&mut training.selected, delta, false));
        training.auto_watch = true;
        assert!(training.open_first_attempt().unwrap());
        assert!(!training.spatial.open);
        let Some(ReplaySource::Battle(sample)) = training.pending_replay.take() else {
            panic!("expected walking-attempt .rtsr replay on the main stage");
        };
        assert_eq!(sample.path, PathBuf::from("attempts/attempt-00000001.rtsr"));
        assert!(sample.follow);

        fs::remove_dir_all(dir).unwrap();
    }
}
