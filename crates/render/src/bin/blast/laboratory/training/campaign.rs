use serde::Deserialize;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const MAX_SNAPSHOT_BYTES: u64 = 256 * 1024;
const EVENT_TAIL_BYTES: u64 = 128 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Campaign {
    pub id: String,
    pub path: PathBuf,
    pub goal: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Details {
    pub last_event: Option<&'static str>,
    pub report: Option<Report>,
}

#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub(super) struct Report {
    pub headline: String,
    pub verdict: String,
    pub summary: String,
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
    is_rts.then_some(Campaign {
        id,
        path,
        goal: text(&task.goal, 520),
    })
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

#[derive(Deserialize)]
struct Event<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    data: Option<ReportEvent>,
}

#[derive(Deserialize)]
struct ReportEvent {
    content: Option<Report>,
}

pub(super) fn details(campaign: &Campaign) -> Details {
    read_details(&campaign.path.join("events.jsonl")).unwrap_or_default()
}

fn read_details(path: &Path) -> io::Result<Details> {
    let mut file = regular_file(path)?;
    let start = file.metadata()?.len().saturating_sub(EVENT_TAIL_BYTES);
    file.seek(SeekFrom::Start(start.saturating_sub(1)))?;
    let mut tail = Vec::new();
    file.take(EVENT_TAIL_BYTES + 1).read_to_end(&mut tail)?;
    let mut lines = tail.split(|byte| *byte == b'\n');
    if start > 0 {
        lines.next(); // The first fragment can start halfway through an event.
    }
    let mut details = Details::default();
    // The writer can be appending. Only consider complete newline-terminated events.
    for line in lines.rev().skip(1) {
        let Ok(event) = serde_json::from_slice::<Event>(line) else {
            continue;
        };
        let status = match event.kind {
            "run_started" | "run_reopened" => {
                details.last_event.get_or_insert("Кампания открыта");
                break;
            }
            "run_finished" => Some("Кампания завершена"),
            "node_evaluated" => Some("Есть оценённый кандидат"),
            "node_failed" => Some("Ошибка оценки кандидата"),
            "report_generated" => {
                if details.report.is_none() {
                    details.report =
                        event
                            .data
                            .and_then(|data| data.content)
                            .map(|report| Report {
                                headline: text(&report.headline, 200),
                                verdict: text(&report.verdict, 620),
                                summary: text(&report.summary, 620),
                            });
                }
                None
            }
            _ => None,
        };
        if details.last_event.is_none() {
            details.last_event = status;
        }
        if details.last_event.is_some() && details.report.is_some() {
            break;
        }
    }
    Ok(details)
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
        let mut journal = vec![b'x'; EVENT_TAIL_BYTES as usize + 64];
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
        let state = details(&campaigns[0]);
        assert_eq!(state.last_event, Some("Кампания завершена"));
        assert_eq!(state.report.unwrap().verdict, "Same score on new maps");

        journal.push(b'\n');
        fs::write(&path, journal).unwrap();
        let state = details(&campaigns[0]);
        assert_eq!(state.last_event, Some("Кампания открыта"));
        assert!(state.report.is_none());
        fs::remove_dir_all(&root).unwrap();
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
