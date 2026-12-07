use super::super::replay_digest::{parse_hex, sha256};
use super::data::{JournalCursor, WalkingDecision, read_journal, valid_walking_decisions};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

const MAX_SNAPSHOT_BYTES: u64 = 256 * 1024;
pub(super) const REPLAYS_PER_PAGE: usize = 4;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Campaign {
    pub id: String,
    pub path: PathBuf,
    pub goal: String,
    pub status: &'static str,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Details {
    pub loading: bool,
    pub finished: bool,
    pub active_attempt: Option<NodeAttempt>,
    pub last_abort: Option<NodeAttempt>,
    pub latest_attempt: Option<NodeAttempt>,
    pub last_event: Option<&'static str>,
    pub scoring: BTreeMap<NodeAttempt, Scoring>,
    pub forecast_check: Option<ForecastCheck>,
    pub walking_check: Option<WalkingCheck>,
    pub report: Option<Report>,
    pub replays: Vec<ReplayArtifact>,
    pub replay_page: usize,
    pub more_replays: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub(super) struct NodeAttempt {
    pub node: u64,
    #[serde(default)]
    pub attempt: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scoring {
    Checking(Option<PairProgress>),
    Publishing,
    Evaluated(Option<BattlePoints>),
    Failed,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub(super) struct PairProgress {
    pub done: u32,
    pub total: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BattlePoints {
    pub candidate_bps: u16,
    pub rules_bps: u16,
    pub pairs: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub(super) enum ForecastArena {
    Tanks10,
    Ridge,
    Crossing,
    Open,
    Shield,
    Spider,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(super) struct ForecastMode {
    wins: u32,
    draws: u32,
    losses: u32,
    pub ticks: u64,
}

impl ForecastMode {
    pub fn half_points(&self) -> u64 {
        u64::from(self.wins) * 2 + u64::from(self.draws)
    }

    fn cases(&self) -> u64 {
        u64::from(self.wins) + u64::from(self.draws) + u64::from(self.losses)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(super) struct ForecastArenaCheck {
    pub cases: u32,
    pub model: ForecastMode,
    pub confidence: ForecastMode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ForecastCheck {
    pub attempt: NodeAttempt,
    pub score: String,
    pub matches: u32,
    pub by_family: BTreeMap<ForecastArena, ForecastArenaCheck>,
}

fn forecast_check(
    receipt: &serde_json::Value,
    attempt: NodeAttempt,
    metric: f64,
) -> Option<ForecastCheck> {
    #[derive(Deserialize)]
    struct Receipt {
        metric: f64,
        matches: u32,
        by_family: BTreeMap<ForecastArena, ForecastArenaCheck>,
    }

    if receipt.get("score_by")?.as_str()? != "worst-family-after-forecast-cost" {
        return None;
    }
    let result: Receipt = serde_json::from_value(receipt.clone()).ok()?;
    if (result.metric - metric).abs() > 1e-9 || result.matches == 0
        || result.by_family.values().map(|row| u64::from(row.cases)).sum::<u64>() != u64::from(result.matches)
        || result.by_family.values().any(|row| row.cases == 0
            || row.model.cases() != u64::from(row.cases)
            || row.confidence.cases() != u64::from(row.cases))
    {
        return None;
    }
    Some(ForecastCheck {
        attempt,
        score: format!("{metric:+.3}"),
        matches: result.matches,
        by_family: result.by_family,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WalkingCheck {
    pub attempt: NodeAttempt,
    pub cases: u32,
    pub model: u32,
    pub rules: u32,
}

fn walking_check(receipt: &serde_json::Value, attempt: NodeAttempt, metric: f64) -> Option<WalkingCheck> {
    #[derive(Deserialize)]
    struct Family {
        cases: u32,
        model: u32,
        rules: u32,
        gains: u32,
        regressions: u32,
    }

    #[derive(Deserialize)]
    struct Receipt {
        metric: f64,
        cases: u32,
        by_family: BTreeMap<String, Family>,
    }

    if receipt.get("score_by")?.as_str()? != "worst-terrain-finish-delta" {
        return None;
    }
    let result: Receipt = serde_json::from_value(receipt.clone()).ok()?;
    if (result.metric - metric).abs() > 1e-9 || result.cases == 0 || result.by_family.len() != 8
        || result.by_family.values().map(|row| u64::from(row.cases)).sum::<u64>() != u64::from(result.cases)
        || result.by_family.values().any(|row| row.cases == 0 || row.model > row.cases || row.rules > row.cases
            || row.gains > row.model || row.regressions > row.rules
            || row.gains > row.cases - row.rules || row.regressions > row.cases - row.model
            || row.model - row.gains != row.rules - row.regressions)
    {
        return None;
    }
    Some(WalkingCheck {
        attempt,
        cases: result.cases,
        model: result.by_family.values().map(|row| row.model).sum(),
        rules: result.by_family.values().map(|row| row.rules).sum(),
    })
}

#[derive(Deserialize)]
struct ScoreProgress {
    attempt: u64,
    #[serde(flatten)]
    pairs: PairProgress,
}

fn score_progress(root: &Path, id: NodeAttempt) -> Option<PairProgress> {
    let path = PathBuf::from(format!("nodes/node_{}/looplab-score-progress.json", id.node));
    let receipt: ScoreProgress = serde_json::from_reader(
        regular_file(&artifact_file(root, &path)?).ok()?.take(4096),
    ).ok()?;
    (receipt.attempt == id.attempt && receipt.pairs.total > 0 && receipt.pairs.done <= receipt.pairs.total)
        .then_some(receipt.pairs)
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub(super) struct Report {
    pub headline: String,
    pub verdict: String,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReplayArtifact {
    pub node: u64,
    pub attempt: u64,
    pub label: String,
    pub side: Option<String>,
    pub score_label: Option<String>,
    pub wire_checksum: Option<u64>,
    pub sha256: Option<[u8; 32]>,
    pub comparison: Option<ReplayComparison>,
    pub walking: Option<WalkingReplay>,
    publication_id: Option<String>,
    root: PathBuf,
    relative_path: PathBuf,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum ReplayRole {
    Candidate,
    Rules,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReplayComparison {
    pub arena: String,
    pub title: String,
    seed: u64,
    pub role: ReplayRole,
    pub tactics: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(super) struct WalkingReplay {
    course: u32,
    pub role: ReplayRole,
    #[serde(default)]
    pub title: String,
    pub goal: [i32; 2],
    pub decisions: Vec<WalkingDecision>,
}

impl ReplayArtifact {
    pub fn role(&self) -> Option<ReplayRole> {
        self.walking.as_ref().map(|walking| walking.role)
            .or_else(|| self.comparison.as_ref().map(|comparison| comparison.role))
    }

    pub fn relative_path(&self) -> &Path {
        &self.relative_path
    }

    pub fn path(&self) -> Option<PathBuf> {
        (self.root.canonicalize().ok()? == self.root).then_some(())?;
        artifact_file(&self.root, &self.relative_path)
    }

    pub fn is_counterpart(&self, other: &Self) -> bool {
        if self.node != other.node || self.attempt != other.attempt || self.root != other.root
            || self.publication_id.is_none() || self.publication_id != other.publication_id
        {
            return false;
        }
        if let Some((a, b)) = self.walking.as_ref().zip(other.walking.as_ref()) {
            return a.course == b.course && a.goal == b.goal && a.role != b.role;
        }
        if self.side.is_none() || self.side != other.side {
            return false;
        }
        self.comparison.as_ref().zip(other.comparison.as_ref()).is_some_and(|(a, b)| {
            a.arena == b.arena && a.seed == b.seed && a.role != b.role
        })
    }
}

#[derive(Deserialize)]
struct ArtifactManifest {
    schema: u32,
    publication_id: Option<String>,
    artifacts: Vec<Artifact>,
}

#[derive(Deserialize)]
struct Artifact {
    kind: String,
    format: String,
    path: PathBuf,
    label: String,
    wire_checksum: Option<String>,
    sha256: Option<String>,
    scope: Option<serde_json::Value>,
    metrics: Option<serde_json::Value>,
}

fn replay_comparison(scope: &serde_json::Value, side: &str) -> Option<ReplayComparison> {
    if !matches!(side, "Allied" | "Enemy") {
        return None;
    }
    let comparison = scope.get("comparison")?;
    let arena = scope.get("arena")?.as_str().filter(|name| !name.is_empty() && name.len() <= 128)?;
    let seed = scope.get("seed")?.as_u64()?;
    let role = serde_json::from_value(comparison.get("role")?.clone()).ok()?;
    let title = text(comparison.get("title").and_then(|title| title.as_str()).unwrap_or(arena), 102);
    let tactics = comparison.get("tactics").and_then(|titles| titles.as_array())
        .iter().flat_map(|titles| titles.iter().skip(1).take(31))
        .map(|title| text(title.as_str().unwrap_or_default(), 56))
        .collect();
    Some(ReplayComparison { arena: arena.to_owned(), title, seed, role, tactics })
}

fn artifact_file(root: &Path, path: &Path) -> Option<PathBuf> {
    let mut full = root.to_path_buf();
    let mut parts = path.components().peekable();
    while let Some(Component::Normal(component)) = parts.next() {
        full.push(component);
        let kind = full.symlink_metadata().ok()?.file_type();
        if parts.peek().is_none() {
            let resolved = full.canonicalize().ok()?;
            return (kind.is_file() && resolved.starts_with(root.canonicalize().ok()?))
                .then_some(resolved);
        }
        if !kind.is_dir() {
            return None;
        }
    }
    None
}

fn node_replays(
    run: &Path,
    node: u64,
    evaluated: &Evaluated,
) -> impl Iterator<Item = ReplayArtifact> {
    let nodes = run.join("nodes");
    let root = nodes.join(format!("node_{node}"));
    let manifest = (|| {
        if !nodes.symlink_metadata().ok()?.file_type().is_dir()
            || !root.symlink_metadata().ok()?.file_type().is_dir()
            || !root
                .canonicalize()
                .ok()?
                .starts_with(run.canonicalize().ok()?)
        {
            return None;
        }
        let relative = match evaluated.publication_id.as_deref() {
            Some(id) => PathBuf::from(format!("replays/manifests/{id}.json")),
            // Legacy indexes are mutable and have no receipt to identify a re-evaluation.
            None if evaluated.attempt == 0 => PathBuf::from("looplab-artifacts.json"),
            None => return None,
        };
        let file = regular_file(&artifact_file(&root, &relative)?).ok()?;
        let mut bytes = Vec::new();
        file.take(MAX_SNAPSHOT_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_SNAPSHOT_BYTES
            || evaluated
                .manifest_sha256
                .is_some_and(|digest| sha256(&bytes) != digest)
        {
            return None;
        }
        let manifest: ArtifactManifest = serde_json::from_slice(&bytes).ok()?;
        (manifest.schema == 1 && manifest.publication_id == evaluated.publication_id)
            .then_some(manifest)
    })();
    let publication_id = evaluated.publication_id.clone();
    let attempt = evaluated.attempt;
    let sealed = publication_id.is_some();
    let hashed_manifest = evaluated.manifest_sha256.is_some();
    manifest
        .into_iter()
        .flat_map(|manifest| manifest.artifacts)
        .filter_map(move |artifact| {
            if artifact.kind != "replay"
                || artifact.format != "rts-vox/rtslab01"
                || artifact.path.extension()?.to_str()? != "rtsr"
            {
                return None;
            }
            let wire_checksum = match artifact.wire_checksum.as_deref() {
                Some(hex) if hex.len() == 16 => Some(u64::from_str_radix(hex, 16).ok()?),
                None if !sealed => None,
                _ => return None,
            };
            let sha256 = match artifact.sha256.as_deref() {
                Some(hex) => Some(parse_hex(hex)?),
                None if !hashed_manifest => None,
                None => return None,
            };
            artifact_file(&root, &artifact.path)?;
            let side = artifact.scope.as_ref()
                .and_then(|scope| scope.get("side")?.as_str()).map(str::to_owned);
            let comparison = if hashed_manifest && sealed {
                artifact.scope.as_ref().zip(side.as_deref())
                    .and_then(|(scope, side)| replay_comparison(scope, side))
            } else {
                None
            };
            let walking = if hashed_manifest && sealed && side.is_none() {
                artifact.scope.as_ref().and_then(|scope| {
                    let mut shot: WalkingReplay = serde_json::from_value(scope.get("walking")?.clone()).ok()?;
                    shot.title = text(if shot.title.is_empty() { &artifact.label } else { &shot.title }, 102);
                    (shot.goal.iter().all(|coordinate| *coordinate >= 0)
                        && valid_walking_decisions(&shot.decisions)).then_some(shot)
                })
            } else {
                None
            };
            let score_label = artifact.metrics.as_ref()
                .and_then(|metrics| metrics.get("score")?.as_f64())
                .filter(|score| score.is_finite())
                .map(|score| format!("{score:+.1}"));
            Some(ReplayArtifact {
                node,
                attempt,
                label: format!("№{node} · {}", text(&artifact.label, 100)),
                side,
                score_label,
                root: root.canonicalize().ok()?,
                relative_path: artifact.path,
                wire_checksum,
                sha256,
                comparison,
                walking,
                publication_id: publication_id.clone(),
            })
        })
}

#[derive(Deserialize)]
struct Task {
    id: String,
    goal: String,
    editable_path: Option<PathBuf>,
    #[serde(default)]
    editables: Vec<Editable>,
}

#[derive(Deserialize)]
struct Editable {
    name: String,
}

fn regular_file(path: &Path) -> io::Result<File> {
    if !path.symlink_metadata()?.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a regular file",
        ));
    }
    File::open(path)
}

fn campaign(path: PathBuf, repo: Option<&Path>) -> Option<Campaign> {
    let id = path.file_name()?.to_str()?.to_owned();
    if !id
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
    {
        return None;
    }
    let snapshot = regular_file(&path.join("task.snapshot.json")).ok()?;
    let task: Task = serde_json::from_reader(snapshot.take(MAX_SNAPSHOT_BYTES)).ok()?;
    let is_rts = task.id.starts_with("rts_vox_")
        || task.id.starts_with("rts_battle_")
        || task
            .editables
            .iter()
            .any(|editable| editable.name == "rts-vox")
        || repo
            .zip(task.editable_path.as_deref())
            .is_some_and(|(repo, path)| path.starts_with(repo));
    is_rts.then(|| Campaign {
        id,
        status: campaign_status(&path),
        path,
        goal: text(&task.goal, 520),
    })
}

fn campaign_status(path: &Path) -> &'static str {
    let read = || -> Option<&'static str> {
        let mut file = regular_file(&path.join("events.jsonl")).ok()?;
        let length = file.metadata().ok()?.len();
        let start = length.saturating_sub(16 * 1024);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut tail = Vec::new();
        file.take(length - start).read_to_end(&mut tail).ok()?;
        tail.split(|&byte| byte == b'\n').rev().find_map(|line| {
            let event: Event = serde_json::from_slice(line).ok()?;
            match event.kind.as_str() {
                "run_finished" => Some("Завершена"),
                "run_reopened" | "run_started" | "node_created" | "node_reset" => Some("В работе"),
                "node_evaluated" => Some("Есть оценённый кандидат"),
                "node_failed" => Some("Ошибка оценки"),
                _ => None,
            }
        })
    };
    read().unwrap_or("Статус уточняется")
}

pub(super) fn list(root: &Path, repo: Option<&Path>) -> io::Result<Vec<Campaign>> {
    match root.symlink_metadata() {
        Ok(meta) if !meta.file_type().is_dir() => return Ok(Vec::new()),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    }
    let mut campaigns: Vec<_> = fs::read_dir(root)?
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let campaign = campaign(entry.path(), repo)?;
            let modified = campaign
                .path
                .join("events.jsonl")
                .symlink_metadata()
                .and_then(|meta| meta.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            Some((modified, campaign))
        })
        .collect();
    campaigns.sort_unstable_by(|(a_time, a), (b_time, b)| {
        b_time.cmp(a_time).then_with(|| a.id.cmp(&b.id))
    });
    Ok(campaigns
        .into_iter()
        .map(|(_, campaign)| campaign)
        .collect())
}

pub(super) fn latest_run(root: &Path) -> Option<(NodeAttempt, PathBuf)> {
    fs::read_dir(root.join("nodes"))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            if !entry.file_type().ok()?.is_dir() {
                return None;
            }
            let number = entry
                .file_name()
                .to_str()?
                .strip_prefix("node_")?
                .parse::<u64>()
                .ok()?;
            let path = entry.path().join("ml-run");
            if !path.symlink_metadata().ok()?.is_dir() {
                return None;
            }
            // Every started fit publishes run.json before writing its first sample.
            if !path.join("run.json").is_file() {
                return None;
            }
            let sidecar = path.join("looplab.json");
            let identity = match regular_file(&sidecar) {
                Ok(file) => {
                    let identity: NodeAttempt = serde_json::from_reader(file.take(8192)).ok()?;
                    (identity.node == number).then_some(identity)?
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    NodeAttempt { node: number, attempt: 0 }
                }
                Err(_) => return None,
            };
            Some((identity, path))
        })
        .max_by_key(|(number, path)| {
            let recent = ["runner.heartbeat", "events.jsonl"]
                .into_iter()
                .any(|file| {
                    path.join(file)
                        .metadata()
                        .and_then(|meta| meta.modified())
                        .ok()
                        .and_then(|stamp| stamp.elapsed().ok())
                        .is_some_and(|age| age.as_secs() < 15)
                });
            (recent, *number)
        })
}

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: String,
    data: Option<EventData>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct EventData {
    content: Option<Report>,
    node_id: Option<u64>,
    node_ids: Vec<u64>,
    generation: Option<u64>,
    attempt: Option<u64>,
    metric: Option<f64>,
    stdout_tail: Option<String>,
    extra_metrics: Option<serde_json::Value>,
    stage: Option<String>,
    phase: Option<String>,
    role: Option<String>,
    status: Option<String>,
    outcome: Option<String>,
}

impl EventData {
    fn battle_points(&self) -> Option<BattlePoints> {
        let metrics = self.extra_metrics.as_ref()?;
        let bps = |key| {
            let value = metrics.get(key)?.as_f64()?;
            (0. ..=1.).contains(&value).then_some((value * 10_000.).round() as u16)
        };
        let count = metrics.get("paired_fights")?.as_f64()?;
        (count >= 1. && count <= f64::from(u32::MAX) && count.fract() == 0.).then_some(())?;
        Some(BattlePoints {
            candidate_bps: bps("candidate_match_points")?,
            rules_bps: bps("rules_match_points")?,
            pairs: count as u32,
        })
    }
}

struct Evaluated {
    attempt: u64,
    order: u64,
    publication_id: Option<String>,
    manifest_sha256: Option<[u8; 32]>,
    forecast_check: Option<ForecastCheck>,
    walking_check: Option<WalkingCheck>,
}

#[derive(Default)]
struct Node {
    attempt: u64,
    evaluating: bool,
    terminal: bool,
    aborted: bool,
    tombstoned: bool,
    evaluated: Option<Evaluated>,
    scoring: Option<Scoring>,
}

#[derive(Default)]
pub(super) struct History {
    path: PathBuf,
    cursor: JournalCursor,
    nodes: BTreeMap<u64, Node>,
    last_event: Option<&'static str>,
    finished: bool,
    report: Option<Report>,
    order: u64,
}

impl History {
    fn fold(&mut self, event: Event) {
        let data = event.data.unwrap_or_default();
        self.order = self.order.saturating_add(1);
        match event.kind.as_str() {
            "run_started" => {
                self.nodes.clear();
                self.report = None;
                self.finished = false;
                self.last_event = Some("Кампания открыта");
            }
            "run_reopened" => {
                self.report = None;
                self.finished = false;
                self.last_event = Some("Кампания открыта");
            }
            "run_finished" => {
                self.finished = true;
                self.last_event = Some("Кампания завершена");
            }
            "report_generated" => {
                if let Some(report) = data.content {
                    self.report = Some(Report {
                        headline: text(&report.headline, 200),
                        verdict: text(&report.verdict, 620),
                        summary: text(&report.summary, 620),
                    });
                }
            }
            "node_tombstoned" => {
                for id in data.node_ids {
                    if let Some(node) = self.nodes.get_mut(&id) {
                        node.tombstoned = true;
                        node.evaluated = None;
                    }
                }
            }
            "phase_progress" if data.stage.as_deref() == Some("eval")
                && data.phase.as_deref() == Some("stage") && data.role.as_deref() == Some("score") =>
            {
                let Some(node) = data.node_id.and_then(|id| self.nodes.get_mut(&id)) else { return };
                if self.finished || data.generation.or(data.attempt) != Some(node.attempt)
                    || !node.evaluating || node.terminal || node.aborted || node.tombstoned
                {
                    return;
                }
                match (data.status.as_deref(), data.outcome.as_deref()) {
                    (Some("started"), _) => node.scoring = Some(Scoring::Checking(None)),
                    (Some("finished"), Some("ok")) => node.scoring = Some(Scoring::Publishing),
                    (Some("finished"), _) => node.scoring = Some(Scoring::Failed),
                    _ => {}
                }
            }
            "node_created" | "node_reset" | "node_abort" | "node_evaluated" | "node_failed"
            | "node_eval_started" | "eval_attempt_withheld" => {
                let Some(id) = data.node_id else { return };
                let stamped = data.generation.or(data.attempt);
                let node = self.nodes.entry(id).or_default();
                match event.kind.as_str() {
                    "node_reset"
                        if !node.tombstoned
                            && stamped.is_none_or(|attempt| attempt == node.attempt) =>
                    {
                        *node = Node {
                            attempt: node.attempt.saturating_add(1),
                            ..Node::default()
                        };
                    }
                    "node_abort" if stamped.is_none_or(|attempt| attempt == node.attempt) => {
                        node.aborted = true;
                        node.evaluated = None;
                        node.scoring = None;
                        if !self.finished {
                            self.last_event = Some("Попытка остановлена");
                        }
                    }
                    kind @ ("node_eval_started" | "eval_attempt_withheld")
                        if stamped == Some(node.attempt)
                            && !node.terminal && !node.aborted && !node.tombstoned =>
                    {
                        node.evaluating = kind == "node_eval_started";
                        if !node.evaluating {
                            node.scoring = None;
                        }
                    }
                    "node_evaluated" | "node_failed"
                        if stamped.unwrap_or(0) == node.attempt
                            && !node.terminal
                            && !node.aborted
                            && !node.tombstoned =>
                    {
                        node.terminal = true;
                        if event.kind == "node_failed" {
                            if node.scoring.is_some() {
                                node.scoring = Some(Scoring::Failed);
                            }
                            self.last_event = Some("Ошибка оценки кандидата");
                        } else if let Some(metric) = data.metric.filter(|value| value.is_finite()) {
                            self.last_event = Some("Есть оценённый кандидат");
                            let receipt = data.stdout_tail.as_deref().and_then(|stdout| {
                                serde_json::from_str::<serde_json::Value>(stdout.lines().last()?)
                                    .ok()
                            });
                            let mut publication_id = None;
                            let mut manifest_sha256 = None;
                            if let Some(receipt) = receipt.as_ref().filter(|receipt| {
                                receipt.get("artifact_manifest_id").is_some()
                                    || receipt.get("artifact_manifest_sha256").is_some()
                            }) {
                                let Some(id) = receipt
                                    .get("artifact_manifest_id")
                                    .and_then(|id| id.as_str())
                                else {
                                    return;
                                };
                                if id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
                                    return;
                                }
                                if let Some(hex) = receipt.get("artifact_manifest_sha256") {
                                    let Some(digest) = hex.as_str().and_then(parse_hex) else {
                                        return;
                                    };
                                    manifest_sha256 = Some(digest);
                                }
                                publication_id = Some(id.to_owned());
                            }
                            let forecast_check = receipt.as_ref().and_then(|receipt| {
                                forecast_check(receipt, NodeAttempt { node: id, attempt: node.attempt }, metric)
                            });
                            let walking_check = receipt.as_ref().and_then(|receipt| {
                                walking_check(receipt, NodeAttempt { node: id, attempt: node.attempt }, metric)
                            });
                            let points = data.battle_points();
                            if node.scoring.is_some() || points.is_some() || forecast_check.is_some() || walking_check.is_some() {
                                node.scoring = Some(Scoring::Evaluated(points));
                            }
                            node.evaluated = Some(Evaluated {
                                attempt: node.attempt,
                                order: self.order,
                                publication_id,
                                manifest_sha256,
                                forecast_check,
                                walking_check,
                            });
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub fn scan(&mut self, campaign: &Campaign, requested_page: usize) -> Details {
        let path = campaign.path.join("events.jsonl");
        if self.path != path {
            *self = Self {
                path: path.clone(),
                ..Self::default()
            };
        }
        let Ok(batch) =
            regular_file(&path).and_then(|mut file| read_journal(&mut file, self.cursor))
        else {
            return Details::default();
        };
        if batch.restarted {
            *self = Self {
                path,
                ..Self::default()
            };
        }
        self.cursor = batch.cursor;
        for event in batch.events {
            self.fold(event);
        }
        if !batch.caught_up {
            return Details {
                loading: true,
                ..Details::default()
            };
        }
        let mut evaluated: Vec<_> = self
            .nodes
            .iter()
            .filter_map(|(&id, node)| Some((id, node.evaluated.as_ref()?)))
            .collect();
        evaluated.sort_unstable_by_key(|(_, entry)| std::cmp::Reverse(entry.order));
        let mut details = Details {
            loading: false,
            finished: self.finished,
            active_attempt: if self.finished {
                None
            } else {
                self.nodes.iter().rev().find_map(|(&id, node)| {
                    (node.evaluating && !node.terminal && !node.aborted && !node.tombstoned)
                        .then_some(NodeAttempt { node: id, attempt: node.attempt })
                })
            },
            last_abort: self.nodes.iter().rev().find_map(|(&id, node)| {
                (node.aborted && !node.tombstoned).then_some(NodeAttempt { node: id, attempt: node.attempt })
            }),
            latest_attempt: self.nodes.iter().rev().find_map(|(&id, node)| {
                (!node.tombstoned).then_some(NodeAttempt { node: id, attempt: node.attempt })
            }),
            last_event: self.last_event,
            forecast_check: evaluated.iter().find_map(|(_, entry)| entry.forecast_check.clone()),
            walking_check: evaluated.iter().find_map(|(_, entry)| entry.walking_check.clone()),
            scoring: self.nodes.iter().filter_map(|(&node_id, node)| {
                if node.aborted || node.tombstoned {
                    return None;
                }
                let id = NodeAttempt { node: node_id, attempt: node.attempt };
                let state = match node.scoring? {
                    Scoring::Checking(_) if !self.finished =>
                        Scoring::Checking(score_progress(&campaign.path, id)),
                    Scoring::Checking(_) | Scoring::Publishing if self.finished => return None,
                    state => state,
                };
                Some((id, state))
            }).collect(),
            report: self.report.clone(),
            ..Details::default()
        };
        details.replays = evaluated
            .into_iter()
            .flat_map(|(id, entry)| node_replays(&campaign.path, id, entry))
            .collect();
        let pages = details.replays.len().div_ceil(REPLAYS_PER_PAGE);
        details.replay_page = requested_page.min(pages.saturating_sub(1));
        details.more_replays = details.replay_page + 1 < pages;
        details
    }
}

fn text(value: &str, max_chars: usize) -> String {
    let flat = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = flat.chars();
    let mut preview: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        preview.push('…');
    }
    preview
}

pub(super) fn url(base: &str, id: &str) -> String {
    let base = base.split_once("/#/").map_or(base, |(base, _)| base);
    format!("{}/#/run/{id}", base.trim_end_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forecast_check_uses_matching_completed_attempts_and_validated_counts() {
        let terminal = |attempt, matches| {
            let receipt = serde_json::json!({
                "metric": -0.5,
                "matches": matches,
                "score_by": "worst-family-after-forecast-cost",
                "by_family": {
                    "tanks10": {
                        "cases": 2,
                        "model": {"wins": 0, "draws": 1, "losses": 1, "ticks": 718},
                        "confidence": {"wins": 1, "draws": 1, "losses": 0, "ticks": 1196}
                    }
                }
            });
            serde_json::json!({
                "type": "node_evaluated", "data": {"node_id": 8, "attempt": attempt, "metric": -0.5,
                                                  "stdout_tail": receipt.to_string()}
            })
        };
        let mut history = History::default();
        history.fold(serde_json::from_value(terminal(0, 2)).unwrap());
        let report = history.nodes[&8].evaluated.as_ref().unwrap().forecast_check.as_ref().unwrap();
        assert_eq!(report.attempt, NodeAttempt { node: 8, attempt: 0 });
        assert_eq!(report.score, "-0.500");
        let row = &report.by_family[&ForecastArena::Tanks10];
        assert_eq!((row.model.half_points(), row.confidence.half_points()), (1, 3));
        assert_eq!((row.model.ticks, row.confidence.ticks), (718, 1196));
        history.fold(serde_json::from_value(serde_json::json!({
            "type": "node_reset", "data": {"node_id": 8, "attempt": 0}
        })).unwrap());
        history.fold(serde_json::from_value(terminal(0, 2)).unwrap());
        assert!(history.nodes[&8].evaluated.is_none());
        history.fold(serde_json::from_value(terminal(1, 3)).unwrap());
        assert!(history.nodes[&8].evaluated.as_ref().unwrap().forecast_check.is_none());
    }

    #[test]
    fn score_progress_requires_a_running_attempt_and_uses_the_looplab_result() {
        let root = std::env::temp_dir().join(format!("rts-score-progress-{}", std::process::id()));
        let node = root.join("nodes/node_2");
        fs::create_dir_all(&node).unwrap();
        let path = root.join("events.jsonl");
        let journal = concat!(
            "{\"type\":\"node_eval_started\",\"data\":{\"node_id\":2,\"generation\":0}}\n",
            "{\"type\":\"phase_progress\",\"data\":{\"node_id\":2,\"generation\":0,\"stage\":\"eval\",\"phase\":\"stage\",\"role\":\"score\",\"status\":\"started\"}}\n",
        );
        fs::write(&path, journal).unwrap();
        let progress = node.join("looplab-score-progress.json");
        fs::write(&progress, r#"{"attempt":1,"done":21,"total":24}"#).unwrap();
        let campaign = Campaign { id: "check".into(), path: root.clone(), goal: String::new(), status: "" };
        let attempt = NodeAttempt { node: 2, attempt: 0 };
        let mut history = History::default();
        assert_eq!(history.scan(&campaign, 0).scoring[&attempt], Scoring::Checking(None));
        fs::write(&progress, r#"{"attempt":0,"done":10,"total":24}"#).unwrap();
        assert_eq!(history.scan(&campaign, 0).scoring[&attempt],
            Scoring::Checking(Some(PairProgress { done: 10, total: 24 })));
        use std::io::Write;
        let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(writer, "{}", r#"{"type":"phase_progress","data":{"node_id":2,"generation":0,"stage":"eval","phase":"stage","role":"score","status":"finished","outcome":"ok"}}"#).unwrap();
        assert_eq!(history.scan(&campaign, 0).scoring[&attempt], Scoring::Publishing);
        writeln!(writer, "{}", r#"{"type":"node_evaluated","data":{"node_id":2,"generation":0,"metric":0.125,"extra_metrics":{"candidate_match_points":0.625,"rules_match_points":0.5,"paired_fights":24}}}"#).unwrap();
        assert_eq!(history.scan(&campaign, 0).scoring[&attempt],
            Scoring::Evaluated(Some(BattlePoints { candidate_bps: 6250, rules_bps: 5000, pairs: 24 })));
        writeln!(writer, "{}", r#"{"type":"node_reset","data":{"node_id":2,"generation":0}}"#).unwrap();
        writeln!(writer, "{}", r#"{"type":"phase_progress","data":{"node_id":2,"generation":0,"stage":"eval","phase":"stage","role":"score","status":"started"}}"#).unwrap();
        assert!(history.scan(&campaign, 0).scoring.is_empty());
        drop(writer);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn campaign_discovery_and_reports_work_without_an_ml_run() {
        let root =
            std::env::temp_dir().join(format!("rts-looplab-campaign-{}", std::process::id()));
        let external = root.join("external-rts");
        let unrelated = root.join("other");
        for dir in [&external, &unrelated] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(
            external.join("task.snapshot.json"),
            br#"{"id":"rts_vox_contact","goal":"Compare two openings"}"#,
        )
        .unwrap();
        fs::write(
            unrelated.join("task.snapshot.json"),
            br#"{"id":"other_project","goal":"Train a classifier"}"#,
        )
        .unwrap();
        let path = external.join("events.jsonl");
        let mut journal = vec![b'x'; 128 * 1024 + 64];
        journal.extend_from_slice(br#"
{"type":"run_started","data":{}}
{"type":"node_evaluated","data":{"metric":0.73125}}
{"type":"report_generated","data":{"trigger":"external","content":{"headline":"Transfer","verdict":"Same score on new maps"}}}
{"type":"run_finished","data":{"reason":"aborted"}}
{"type":"run_reopened","data":{}}"#);
        fs::write(&path, &journal).unwrap();

        let campaigns = list(&root, None).unwrap();
        assert_eq!(campaigns.len(), 1);
        assert_eq!(campaigns[0].id, "external-rts");
        assert_eq!(campaigns[0].goal, "Compare two openings");
        let mut history = History::default();
        let state = history.scan(&campaigns[0], 0);
        assert_eq!(state.last_event, Some("Кампания завершена"));
        assert!(state.finished);
        assert_eq!(state.report.unwrap().verdict, "Same score on new maps");

        journal.push(b'\n');
        fs::write(&path, journal).unwrap();
        let state = history.scan(&campaigns[0], 0);
        assert_eq!(state.last_event, Some("Кампания открыта"));
        assert!(!state.finished);
        assert!(state.report.is_none());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn sealed_walking_checks_pair_only_the_same_course_and_validate_finishes() {
        let run = std::env::temp_dir().join(format!("rts-looplab-walking-{}", std::process::id()));
        let node = run.join("nodes/node_0");
        let manifests = node.join("replays/manifests");
        fs::create_dir_all(&manifests).unwrap();
        fs::write(node.join("walk.rtsr"), b"fixture").unwrap();
        let id = "0011223344556677889900aabbccddee";
        let entry = |role, course| serde_json::json!({
            "kind":"replay", "format":"rts-vox/rtslab01", "path":"walk.rtsr", "label":"Овраг",
            "sha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "wire_checksum":"0011223344556677",
            "scope":{"walking":{"course":course,"role":role,"title":"Овраг · Паук","goal":[410,316],
                                "decisions":[[0,"rules"],[12,"learned"]]}}
        });
        let manifest = serde_json::json!({"schema":1,"publication_id":id,"artifacts":[
            entry("candidate",0), entry("rules",0), entry("rules",1)
        ]}).to_string();
        fs::write(manifests.join(format!("{id}.json")), &manifest).unwrap();
        let mut evaluated = Evaluated {
            attempt: 0, order: 0, publication_id: Some(id.into()), manifest_sha256: None,
            forecast_check: None, walking_check: None,
        };
        assert!(node_replays(&run, 0, &evaluated).all(|recording| recording.walking.is_none()));
        evaluated.manifest_sha256 = Some(sha256(manifest.as_bytes()));
        let replays: Vec<_> = node_replays(&run, 0, &evaluated).collect();
        assert!(replays[0].is_counterpart(&replays[1]));
        assert!(!replays[0].is_counterpart(&replays[2]));
        let walker = replays[0].walking.as_ref().unwrap();
        assert_eq!(walker.title, "Овраг · Паук");
        assert_eq!(walker.goal, [410,316]);
        assert!(walker.decisions.len() == 2);

        let families: BTreeMap<_, _> = (0..8).map(|family| (family.to_string(),
            serde_json::json!({"cases":2,"model":2,"rules":1,"gains":1,"regressions":0}))).collect();
        let mut receipt = serde_json::json!({"score_by":"worst-terrain-finish-delta","metric":0.5625,
                                             "cases":16,"by_family":families});
        let attempt = NodeAttempt { node: 0, attempt: 0 };
        assert_eq!(walking_check(&receipt, attempt, 0.5625),
            Some(WalkingCheck { attempt, cases: 16, model: 16, rules: 8 }));
        receipt["by_family"]["0"]["regressions"] = 1.into();
        assert!(walking_check(&receipt, attempt, 0.5625).is_none());
        fs::remove_dir_all(&run).unwrap();
    }

    #[test]
    fn replay_history_keeps_old_results_and_rejects_late_attempts_and_tombstones() {
        let run = std::env::temp_dir().join(format!("rts-artifacts-{}", std::process::id()));
        let node = run.join("nodes/node_0");
        let manifests = node.join("replays/manifests");
        fs::create_dir_all(&manifests).unwrap();
        fs::write(node.join("game.rtsr"), b"fixture").unwrap();
        fs::write(run.join("nodes/other.rtsr"), b"fixture").unwrap();
        fs::write(
            node.join("looplab-artifacts.json"),
            br#"{"schema":1,"artifacts":[
            {"format":"rts-vox/rtslab01","kind":"replay","label":"Allied","path":"game.rtsr","scope":{"side":"Allied"},"metrics":{"score":120.5}},
            {"format":"rts-vox/rtslab01","kind":"replay","label":"Outside","path":"../other.rtsr"}
        ]}"#,
        )
        .unwrap();
        let events = run.join("events.jsonl");
        let evaluated =
            r#"{"type":"node_evaluated","data":{"node_id":0,"generation":0,"metric":1}}"#;
        let mut journal = format!("{evaluated}\n");
        let noise = format!(
            "{{\"type\":\"log\",\"data\":{{\"msg\":\"{}\"}}}}\n",
            "x".repeat(4096)
        );
        journal.push_str(&noise.repeat(160));
        fs::write(&events, &journal).unwrap();
        let mut history = History::default();
        let campaign = Campaign {
            id: "fixture".into(),
            path: run.clone(),
            goal: String::new(),
            status: "В работе",
        };
        assert!(history.scan(&campaign, 0).loading);
        let state = history.scan(&campaign, 0);
        assert_eq!(state.replays.len(), 1);
        assert_eq!(state.replays[0].side.as_deref(), Some("Allied"));
        assert_eq!(state.replays[0].score_label.as_deref(), Some("+120.5"));
        assert_eq!(
            state.replays[0].path(),
            Some(node.join("game.rtsr").canonicalize().unwrap())
        );

        let retry = r#"{"type":"node_reset","data":{"node_id":0,"generation":0}}"#;
        journal.push_str(&format!("{retry}\n{evaluated}\n"));
        fs::write(&events, &journal).unwrap();
        assert!(history.scan(&campaign, 0).replays.is_empty());

        let id = "0011223344556677889900aabbccddee";
        let selected = serde_json::json!({"schema":1,"publication_id":id,"artifacts":[{
            "format":"rts-vox/rtslab01", "kind":"replay", "label":"Retry", "path":"game.rtsr",
            "wire_checksum":"0011223344556677",
            "sha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        }]});
        let published_path = manifests.join(format!("{id}.json"));
        let published_bytes = selected.to_string();
        let digest: String = sha256(published_bytes.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        fs::write(&published_path, &published_bytes).unwrap();
        let receipt = serde_json::json!({"type":"node_evaluated","data":{
            "node_id":0,"generation":1,"metric":1,
            "stdout_tail":serde_json::json!({"artifact_manifest_id":id,"artifact_manifest_sha256":digest}).to_string()
        }});
        journal.push_str(&format!("{receipt}\n{evaluated}\n"));
        fs::write(&events, &journal).unwrap();
        let state = history.scan(&campaign, 0);
        assert_eq!(state.replays.len(), 1);
        assert_eq!(state.replays[0].label, "№0 · Retry");
        assert_eq!(state.replays[0].wire_checksum, Some(0x0011223344556677));
        assert_eq!(state.replays[0].sha256, Some(sha256(b"")));
        fs::write(&published_path, format!("{published_bytes}\n")).unwrap();
        assert!(history.scan(&campaign, 0).replays.is_empty());
        fs::write(&published_path, published_bytes).unwrap();
        assert_eq!(history.scan(&campaign, 0).replays.len(), 1);

        let tombstone = r#"{"type":"node_tombstoned","data":{"node_ids":[0]}}"#;
        journal.push_str(&format!("{tombstone}\n{receipt}\n"));
        fs::write(&events, &journal).unwrap();
        assert!(history.scan(&campaign, 0).replays.is_empty());
        fs::remove_dir_all(run).unwrap();
    }

    #[test]
    fn older_evaluations_remain_accessible_and_removing_a_page_clamps_the_selection() {
        let run = std::env::temp_dir().join(format!("rts-looplab-replay-pages-{}", std::process::id()));
        for id in 0..2 {
            let node = run.join("nodes").join(format!("node_{id}"));
            fs::create_dir_all(&node).unwrap();
            fs::write(node.join("game.rtsr"), b"fixture").unwrap();
            let artifacts: Vec<_> = (0..REPLAYS_PER_PAGE)
                .map(|index| serde_json::json!({
                    "format":"rts-vox/rtslab01", "kind":"replay", "label":format!("Реплей {index}"),
                    "path":"game.rtsr"
                }))
                .collect();
            fs::write(node.join("looplab-artifacts.json"),
                serde_json::json!({"schema":1,"artifacts":artifacts}).to_string()).unwrap();
        }
        let events = run.join("events.jsonl");
        let mut journal = (0..3).map(|id| {
            serde_json::json!({"type":"node_evaluated","data":{"node_id":id,"metric":1}}).to_string()
        }).collect::<Vec<_>>().join("\n");
        journal.push('\n');
        fs::write(&events, &journal).unwrap();
        let campaign = Campaign {
            id: "fixture".into(),
            path: run.clone(),
            goal: String::new(),
            status: "В работе",
        };
        let mut history = History::default();
        let newest = history.scan(&campaign, 0);
        assert!(newest.more_replays);
        assert_eq!(newest.replays.len(), 2 * REPLAYS_PER_PAGE);
        assert_eq!(newest.replays[0].label, "№1 · Реплей 0");
        let older = history.scan(&campaign, 1);
        assert_eq!(older.replay_page, 1);
        assert!(!older.more_replays);
        assert_eq!(older.replays.len(), 2 * REPLAYS_PER_PAGE);
        assert_eq!(older.replays[REPLAYS_PER_PAGE].label, "№0 · Реплей 0");

        journal.push_str("{\"type\":\"node_tombstoned\",\"data\":{\"node_ids\":[0]}}\n");
        fs::write(&events, &journal).unwrap();
        let remaining = history.scan(&campaign, 1);
        assert!(!remaining.more_replays);
        assert_eq!(remaining.replay_page, 0);
        assert_eq!(remaining.replays, newest.replays[..REPLAYS_PER_PAGE]);
        let mut training = super::super::Training::new(bevy::prelude::TextFont::default());
        training.campaign_id = Some(campaign.id.clone());
        training.campaigns.push(campaign);
        training.campaign_details = Some(newest);
        let before = training.campaign_sample(REPLAYS_PER_PAGE - 1).unwrap();
        let after = training.campaign_sample(REPLAYS_PER_PAGE).unwrap();
        use super::super::WatchAction;
        assert_eq!(
            training.adjacent_battle_sample(&before, WatchAction::Next),
            Some(REPLAYS_PER_PAGE)
        );
        assert_eq!(
            training.adjacent_battle_sample(&after, WatchAction::Previous),
            Some(REPLAYS_PER_PAGE - 1)
        );
        fs::remove_dir_all(run).unwrap();
    }

    #[test]
    fn scorer_pairs_require_a_receipt_and_match_by_node_arena_seed_and_side() {
        let run = std::env::temp_dir().join(format!("rts-scored-pair-{}", std::process::id()));
        let node = run.join("nodes/node_0");
        let manifests = node.join("replays/manifests");
        fs::create_dir_all(&manifests).unwrap();
        fs::write(node.join("game.rtsr"), b"fixture").unwrap();
        let publication_id = "0123456789abcdef0123456789abcdef";
        let entry = |role, side| serde_json::json!({
            "kind":"replay", "format":"rts-vox/rtslab01", "path":"game.rtsr", "label":"Бой",
            "sha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "wire_checksum":"0011223344556677",
            "scope":{"arena":"generated_ridge_73161_00", "seed":73161, "side": side,
                     "comparison":{"role":role, "title":"Гряда 3×3",
                                   "tactics":["Обычные правила","Штатная модель"]}}
        });
        let manifest = serde_json::json!({"schema":1,"publication_id":publication_id,"artifacts":[
            entry("candidate", "Allied"), entry("rules", "Allied"), entry("rules", "Enemy")
        ]}).to_string();
        fs::write(manifests.join(format!("{publication_id}.json")), &manifest).unwrap();
        let mut receipt = Evaluated {
            attempt: 0, order: 0, publication_id: Some(publication_id.into()), manifest_sha256: None,
            forecast_check: None,
            walking_check: None,
        };
        assert!(node_replays(&run, 0, &receipt).all(|recording| recording.comparison.is_none()));
        receipt.manifest_sha256 = Some(sha256(manifest.as_bytes()));
        let replays: Vec<_> = node_replays(&run, 0, &receipt).collect();
        assert_eq!(replays.len(), 3);
        assert!(replays[0].is_counterpart(&replays[1]));
        assert!(!replays[0].is_counterpart(&replays[2]));
        assert_eq!(replays[0].path(), replays[1].path());
        assert_eq!(replays[0].comparison.as_ref().unwrap().tactics, ["Штатная модель"]);
        let mut old = replays[1].clone();
        old.attempt = 1;
        assert!(!replays[0].is_counterpart(&old));
        fs::remove_dir_all(run).unwrap();
    }

    #[test]
    fn campaign_links_target_the_selected_run() {
        let expected = "http://127.0.0.1:18765/#/run/new-run";
        assert_eq!(url("http://127.0.0.1:18765/", "new-run"), expected);
        assert_eq!(
            url("http://127.0.0.1:18765/#/run/old-run", "new-run"),
            expected
        );
    }
}
