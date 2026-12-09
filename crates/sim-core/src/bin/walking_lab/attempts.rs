//! Bounded replay recording for the walking and navigation workers.

use super::write_atomic;
use rayon::prelude::*;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

const ATTEMPT_LIMIT: usize = 300;

pub(super) struct Attempts {
    directory: PathBuf,
    every: u64,
    ordinal: u64,
    leaders: bool,
}

type Progress = (u32, Option<u64>);

pub(super) type LiveAttempt = (PathBuf, mpsc::Sender<Progress>);
type Recording = (usize, u64, io::Result<(f64, Vec<u8>)>);

impl Attempts {
    pub(super) fn open(watch_every: Option<&str>) -> io::Result<Option<Self>> {
        let Some(directory) = std::env::var_os("RTS_ML_ATTEMPT_DIR").filter(|p| !p.is_empty())
        else {
            return Ok(None);
        };
        let every = watch_every
            .map(str::to_owned)
            .or_else(|| std::env::var("RTS_ML_ATTEMPT_EVERY").ok())
            .as_deref()
            .unwrap_or("10")
            .parse::<u64>()
            .map_err(io::Error::other)?;
        let leaders = std::env::var("RTS_ML_RECORD_LEADERS").as_deref() == Ok("1");
        if every == 0 && !leaders {
            return Ok(None);
        }
        let mut attempts = Self::new(PathBuf::from(directory), every)?;
        attempts.leaders = leaders;
        Ok(Some(attempts))
    }

    pub(super) fn new(directory: PathBuf, every: u64) -> io::Result<Self> {
        fs::create_dir_all(&directory)?;
        let files = Self::files(&directory)?;
        let ordinal = files.iter().map(|(ordinal, _)| *ordinal).max().unwrap_or(0);
        Self::prune(files)?;
        Ok(Self {
            directory,
            every,
            ordinal,
            leaders: false,
        })
    }

    pub(super) fn files(directory: &Path) -> io::Result<Vec<(u64, PathBuf)>> {
        let mut files = Vec::new();
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(digits) = name
                .to_str()
                .and_then(|s| s.strip_prefix("attempt-"))
                .and_then(|s| s.strip_suffix(".rtsr"))
            {
                if digits.len() >= 8 && digits.bytes().all(|b| b.is_ascii_digit()) {
                    if let Ok(ordinal) = digits.parse::<u64>() {
                        if entry.file_type()?.is_file() {
                            files.push((ordinal, entry.path()));
                        }
                    }
                }
            }
        }
        Ok(files)
    }

    fn prune(mut files: Vec<(u64, PathBuf)>) -> io::Result<()> {
        let mut excess = files.len().saturating_sub(ATTEMPT_LIMIT);
        if excess == 0 {
            return Ok(());
        }
        files.sort_unstable_by_key(|(ordinal, _)| *ordinal);
        let newest = files.last().map(|(ordinal, _)| *ordinal);
        let mut blocked = None;
        for (ordinal, path) in files {
            if ordinal == 1 || Some(ordinal) == newest {
                continue;
            }
            match fs::remove_file(path) {
                Ok(()) => excess -= 1,
                Err(e) if e.kind() == io::ErrorKind::NotFound => excess -= 1,
                // A reader may hold an old attempt open with delete sharing disabled.
                Err(e) => blocked = Some(e),
            }
            if excess == 0 {
                return Ok(());
            }
        }
        Err(blocked.unwrap_or_else(|| io::Error::other("could not prune walking attempts")))
    }

    pub(super) fn has_sample(&self, population: usize) -> bool {
        self.every > 0 && population > 0
            && (self.ordinal == 0 || population as u64 >= self.every - self.ordinal % self.every)
    }

    pub(super) fn batch(&mut self, pop: usize) -> impl Iterator<Item = (usize, u64)> {
        let start = self.ordinal;
        let every = self.every;
        let scan = if self.has_sample(pop) { pop } else { 0 };
        self.ordinal += pop as u64;
        (0..scan).filter_map(move |candidate| {
            let ordinal = start + candidate as u64 + 1;
            (every > 0 && (ordinal == 1 || ordinal % every == 0)).then_some((candidate, ordinal))
        })
    }

    pub(super) fn record_batch(
        &mut self,
        population: usize,
        out: &mut impl Write,
        scenario: &str,
        evaluate: impl FnOnce() -> Vec<String> + Send,
        live: bool,
        record: impl Fn(usize, Option<LiveAttempt>) -> io::Result<(f64, Vec<u8>)> + Sync,
    ) -> Vec<String> {
        let start = self.ordinal;
        let samples: Vec<_> = self.batch(population).collect();
        let live_ordinal = samples.first().filter(|_| live).map(|&(_, ordinal)| ordinal);
        let run = |stream: Option<LiveAttempt>| {
            // Reserve the first visual attempt before the rest of the batch.
            // Even on one worker it can publish ticks before the scores return.
            rayon::join(|| {
                let mut samples = samples.into_iter();
                let first = stream.and_then(|stream| samples.next().map(|(candidate, ordinal)| {
                    (candidate, ordinal, record(candidate, Some(stream)))
                }));
                let remaining = samples.collect::<Vec<_>>().into_par_iter()
                    .map(|(candidate, ordinal)| (candidate, ordinal, record(candidate, None)))
                    .collect::<Vec<_>>();
                first.into_iter().chain(remaining).collect::<Vec<_>>()
            }, evaluate)
        };
        let (recordings, scores) = self.stream(live_ordinal, out, scenario, run);
        self.finish_batch(population, out, scenario, start, recordings, scores.iter().map(String::as_str), record);
        scores
    }

    #[allow(dead_code)]
    pub(super) fn record_scored_batch<T: Send>(
        &mut self,
        population: usize,
        out: &mut impl Write,
        scenario: &str,
        live: bool,
        evaluate: impl Fn(usize, Option<f64>) -> T + Sync,
        fitness: impl Fn(&T) -> &str,
        record: impl Fn(usize, Option<LiveAttempt>) -> io::Result<(f64, Vec<u8>)> + Sync,
    ) -> Vec<T> {
        let start = self.ordinal;
        let samples = self.batch(population).collect::<std::collections::BTreeMap<_, _>>();
        let first = samples.first_key_value().filter(|_| live).map(|(&index, &ordinal)| (index, ordinal));
        let run = |stream| {
            let first = first.map(|(index, ordinal)| (index, ordinal, record(index, stream)));
            let compute = |candidate, recording: Option<Recording>| {
                let recorded_score = recording.as_ref().and_then(|row| row.2.as_ref().ok())
                    .map(|(score, _)| *score);
                (evaluate(candidate, recorded_score), recording)
            };
            let first_index = first.as_ref().map(|row| row.0);
            let mut rows = (0..population).into_par_iter()
                .map(|candidate| {
                    if Some(candidate) == first_index {
                        return None;
                    }
                    let recording = samples.get(&candidate).map(|&ordinal| {
                        (candidate, ordinal, record(candidate, None))
                    });
                    Some(compute(candidate, recording))
                })
                .collect::<Vec<_>>();
            if let Some(recording) = first {
                let index = recording.0;
                rows[index] = Some(compute(index, Some(recording)));
            }
            rows.into_iter().map(|row| row.expect("evaluated candidate")).collect::<Vec<_>>()
        };
        let rows = self.stream(first.map(|(_, ordinal)| ordinal), out, scenario, run);
        let (scores, recordings): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
        self.finish_batch(population, out, scenario, start, recordings.into_iter().flatten().collect(), scores.iter().map(fitness), record);
        scores
    }

    fn stream<R: Send>(
        &self,
        live_ordinal: Option<u64>,
        out: &mut impl Write,
        scenario: &str,
        run: impl FnOnce(Option<LiveAttempt>) -> R + Send,
    ) -> R {
        if let Some(ordinal) = live_ordinal {
            let path = self.directory.join(format!("attempt-{ordinal:08}.live.rtsr"));
            rayon::in_place_scope(|scope| {
                let (ticks, progress) = mpsc::channel();
                let (result, batch) = mpsc::channel();
                scope.spawn(move |_| {
                    let _ = result.send(run(Some((path, ticks))));
                });
                for (tick, hash) in progress {
                    let seal = hash.map_or_else(|| "-".into(), |hash| hash.to_string());
                    writeln!(out, "LIVE_WALK\t{ordinal}\t{scenario}\t{tick}\t{seal}").unwrap();
                    out.flush().unwrap();
                }
                batch.recv().expect("walking live evaluation result")
            })
        } else {
            run(None)
        }
    }

    fn finish_batch<'a>(
        &self,
        population: usize,
        out: &mut impl Write,
        scenario: &str,
        start: u64,
        mut recordings: Vec<Recording>,
        scores: impl Iterator<Item = &'a str>,
        record: impl Fn(usize, Option<LiveAttempt>) -> io::Result<(f64, Vec<u8>)>,
    ) {
        let leader = if self.leaders && population > 1 {
            first_best(scores)
        } else {
            None
        };
        if let Some(candidate) = leader {
            if !recordings.iter().any(|(index, _, _)| *index == candidate) {
                recordings.push((candidate, start + candidate as u64 + 1, record(candidate, None)));
                recordings.sort_unstable_by_key(|(_, ordinal, _)| *ordinal);
            }
        }
        for (candidate, ordinal, recording) in recordings {
            match recording.and_then(|(score, bytes)| {
                self.publish(ordinal, &bytes)?;
                Ok(score)
            }) {
                Ok(score) => {
                    let marker = if Some(candidate) == leader { "\tleader" } else { "" };
                    writeln!(out, "WATCH_SAMPLE\t{ordinal}\t{candidate}\t{scenario}\t{score:.3}{marker}").unwrap();
                    out.flush().unwrap();
                }
                Err(error) => eprintln!("walking/navigation attempt {ordinal}: {error}"),
            }
        }
    }

    pub(super) fn publish(&self, ordinal: u64, bytes: &[u8]) -> io::Result<()> {
        let path = self.directory.join(format!("attempt-{ordinal:08}.rtsr"));
        let staging = path.with_added_extension(format!("partial.{}", std::process::id()));
        write_atomic(&path, &staging, bytes, false)?;
        if let Err(e) = Self::files(&self.directory).and_then(Self::prune) {
            eprintln!("walking attempt retention: {e}");
        }
        Ok(())
    }
}

fn first_best<'a>(scores: impl Iterator<Item = &'a str>) -> Option<usize> {
    // Both clients rank the transmitted, rounded fitness and keep the first tie.
    let mut best = None;
    for (index, row) in scores.enumerate() {
        let Ok(fitness) = row.split(':').next().unwrap_or_default().parse::<f64>() else {
            continue;
        };
        if fitness.is_finite() && best.is_none_or(|(_, score)| fitness > score) {
            best = Some((index, fitness));
        }
    }
    best.map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn leader_uses_the_wire_ranking_and_records_each_candidate_once() {
        let directory = std::env::temp_dir().join(format!("rts-attempt-leaders-{}", std::process::id()));
        let mut attempts = Attempts::new(directory.clone(), 10).unwrap();
        attempts.leaders = true;
        let calls = AtomicUsize::new(0);
        let evaluate = || ["1.00:9.00", "2.00:1.00", "2.00:5.00"].map(str::to_owned).into();
        let record = |candidate, _: Option<LiveAttempt>| {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok((0., vec![candidate as u8]))
        };
        let mut out = Vec::new();
        assert_eq!(attempts.record_batch(3, &mut out, "course", evaluate, false, record), evaluate());
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(
            String::from_utf8_lossy(&out),
            "WATCH_SAMPLE\t1\t0\tcourse\t0.000\nWATCH_SAMPLE\t2\t1\tcourse\t0.000\tleader\n"
        );
        attempts.every = 1;
        out.clear();
        attempts.record_batch(3, &mut out, "course", evaluate, false, record);
        assert_eq!(calls.load(Ordering::Relaxed), 5);
        assert!(String::from_utf8_lossy(&out).contains("WATCH_SAMPLE\t5\t1\tcourse\t0.000\tleader\n"));
        attempts.every = 0;
        out.clear();
        attempts.record_batch(3, &mut out, "course", evaluate, false, record);
        assert_eq!(calls.load(Ordering::Relaxed), 6);
        assert_eq!(
            String::from_utf8_lossy(&out),
            "WATCH_SAMPLE\t8\t1\tcourse\t0.000\tleader\n"
        );
        fs::remove_dir_all(directory).unwrap();
    }
}
