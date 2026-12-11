//! Local laboratory recording: one initial physical snapshot and ordered inputs.
//! Scrubbing replays in bounded chunks; it never modifies the recorded tape.
use super::*;
use sim_core::blast::battle::commands::{CommandPhase, Producer};
use sim_core::range_replay::{Tape, MAX_COMMANDS, MAX_FILE, MAX_SNAPSHOT};
use std::{
    io::Write,
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
        mpsc::{self, Receiver, TryRecvError},
        Arc, Mutex,
    },
};

// Seek checkpoints are only a transient acceleration, never part of the file.
const CACHE_BYTES: usize = 48 * 1024 * 1024;
const CACHE_COUNT: usize = 3;
const CACHE_INTERVAL: u32 = 240;
const SEEK_CANCELLED: u64 = u64::MAX;
const TERMINAL_STATE_MISMATCH: &str = "Состояние последнего тика не совпало с записью. \
    Если запись сделана в другой версии игры, откройте её в исходной сборке.";

struct PreparedFile {
    path: std::path::PathBuf,
    tape: Tape,
}

impl PreparedFile {
    fn load(
        path: &std::path::Path,
        checksum: Option<u64>,
        expected_sha256: Option<[u8; 32]>,
    ) -> Result<Self, String> {
        let bytes = crate::snapshot_file::read_file(path, MAX_FILE).map_err(|e| e.to_string())?;
        if checksum.is_some_and(|value| !bytes.ends_with(&value.to_le_bytes()))
            || expected_sha256.is_some_and(|digest| super::replay_digest::sha256(&bytes) != digest)
        {
            return Err("Файл записи не совпадает с опубликованным артефактом".into());
        }
        let tape = Tape::decode(&bytes).ok_or("Файл записи повреждён или несовместим")?;
        Ok(Self { path: path.to_owned(), tape })
    }
}

struct Job {
    sim: BlastRange,
    next: usize,
    effects: fire::Effects,
    trace_actor: Option<usize>,
    traced_from: Option<u32>,
    battle_traced_from: Option<u32>,
    battle_trace: bool,
    step_review: super::locomotion::StepReview,
}
struct Cached {
    tick: u32,
    next: usize,
    config: ExplosionConfig,
    snapshot: Vec<u8>,
    effects: fire::Effects,
}

#[derive(Default)]
struct SeekCache {
    entries: Vec<Cached>,
    enabled: bool,
}

struct SeekProgress {
    target: AtomicU64,
    tick: AtomicU32,
    support_trace: AtomicBool,
    battle_trace: AtomicBool,
}

impl SeekProgress {
    fn new(start: u32, target: u32) -> Self {
        Self {
            target: AtomicU64::new(u64::from(target)),
            tick: AtomicU32::new(start),
            support_trace: AtomicBool::new(false),
            battle_trace: AtomicBool::new(false),
        }
    }
}

struct SeekTask {
    progress: Arc<SeekProgress>,
    result: Mutex<Receiver<SeekReply>>,
}

impl Drop for SeekTask {
    fn drop(&mut self) {
        self.progress.target.store(SEEK_CANCELLED, Relaxed);
    }
}

struct SeekReply {
    target: u32,
    cache: SeekCache,
    scene: Result<(BlastRange, fire::Effects), String>,
    step_review: Option<super::locomotion::StepReview>,
    battle_trace: bool,
}

impl SeekCache {
    fn new(snapshot_bytes: usize) -> Self {
        Self {
            enabled: snapshot_bytes <= CACHE_BYTES,
            ..default()
        }
    }

    fn remember(&mut self, job: &Job) {
        if !self.enabled || self.entries.iter().any(|entry| entry.tick == job.sim.tick) {
            return;
        }
        let snapshot = job.sim.snapshot();
        if snapshot.len() > CACHE_BYTES {
            self.entries.clear();
            self.enabled = false;
            return;
        }
        while self.entries.len() >= CACHE_COUNT
            || self.entries.iter().map(|entry| entry.snapshot.len()).sum::<usize>() + snapshot.len()
                > CACHE_BYTES
        {
            self.entries.remove(0);
        }
        self.entries.push(Cached {
            tick: job.sim.tick,
            next: job.next,
            config: job.sim.config,
            snapshot,
            effects: job.effects.clone(),
        });
    }
}

impl Job {
    fn restore(tape: &Tape, cache: &SeekCache, target: u32) -> Result<Self, String> {
        let cached = cache
            .entries
            .iter()
            .filter(|entry| entry.tick <= target)
            .max_by_key(|entry| entry.tick);
        let (config, snapshot, next, mut effects) = cached.map_or_else(
            || (tape.config, tape.snapshot.as_slice(), 0, fire::Effects::default()),
            |entry| (entry.config, entry.snapshot.as_slice(), entry.next, entry.effects.clone()),
        );
        let mut sim =
            BlastRange::restore(config, snapshot).ok_or("Не удалось восстановить снимок записи")?;
        sim.set_physics_workers(1);
        sim.set_navigation_workers(1);
        effects.before(&sim);
        Ok(Self {
            sim,
            next,
            effects,
            trace_actor: None,
            traced_from: None,
            battle_traced_from: None,
            battle_trace: false,
            step_review: Default::default(),
        })
    }

    fn apply_at(&mut self, tape: &Tape) -> Result<(), String> {
        tape.apply_tactics(&mut self.sim);
        while let Some(record) = tape
            .records
            .get(self.next)
            .filter(|record| record.assigned_tick == self.sim.tick)
        {
            let outcome = self.sim.execute_command(record.command);
            if outcome != record.outcome {
                return Err(format!(
                    "Команда на тике {} воспроизведена иначе: {:?} вместо {:?}",
                    self.sim.tick, outcome, record.outcome
                ));
            }
            self.next += 1;
        }
        Ok(())
    }

    fn step(&mut self, tape: &Tape) -> Result<(), String> {
        self.apply_at(tape)?;
        self.effects.before(&self.sim);
        self.sim.step();
        self.effects.capture(&self.sim);
        Ok(())
    }

    fn finish(
        mut self,
        tape: &Tape,
        cache: &mut SeekCache,
    ) -> Result<(BlastRange, fire::Effects), String> {
        if self.sim.tick == tape.end {
            // Commands submitted on the terminal tick belong to the stopped state.
            self.apply_at(tape)?;
            if self.sim.state_hash() != tape.end_hash {
                return Err(TERMINAL_STATE_MISMATCH.into());
            }
        } else if self.sim.tick > tape.start {
            cache.remember(&self);
        }
        Ok((self.sim, self.effects))
    }
}

fn seek_in_background(tape: &Tape, mut cache: SeekCache, progress: &SeekProgress) -> Option<SeekReply> {
    let mut job: Option<Job> = None;
    let (target, scene, step_review, battle_trace) = loop {
        let target = u32::try_from(progress.target.load(Relaxed)).ok()?;
        let want_battle_trace = progress.battle_trace.load(Relaxed);
        let battle_trace_from = (want_battle_trace && target > tape.start).then(|| {
            // `modding::battle_ai` permits `decision_ticks` in `1..=300`. Step across
            // the full 300-tick maximum decision period so cached checkpoints never skip
            // the most recent AI decision.
            const MAX_BATTLE_DECISION_TICKS: u32 = 300;
            target.saturating_sub(MAX_BATTLE_DECISION_TICKS + 1).max(tape.start)
        });
        // A paused frame uses the same recent decisions as playback through that frame.
        let trace_from = (progress.support_trace.load(Relaxed) && target > tape.start)
            .then(|| target.saturating_sub(super::locomotion::STEP_REVIEW_TICKS + 1).max(tape.start));
        if job.as_ref().is_none_or(|job| {
            job.sim.tick > target
                || want_battle_trace && !job.battle_trace
                || battle_trace_from.is_some_and(|b_start| {
                    job.sim.tick > b_start
                        && job.battle_traced_from.is_none_or(|traced| traced > b_start)
                })
                || trace_from.is_some_and(|start| {
                    job.sim.tick > start && job.traced_from.is_none_or(|traced| traced > start)
                })
        }) {
            // Drop any superseded seek world before restoring its replacement so two
            // worker worlds and the displayed scene are never co-resident on 13 GiB maps.
            drop(job.take());
            // Snapshots omit diagnostics. Restore before the requested trace window.
            let restore_through = match (battle_trace_from, trace_from) {
                (Some(b), Some(s)) => b.min(s),
                (Some(b), None) => b,
                (None, Some(s)) => s,
                (None, None) => target,
            };
            match Job::restore(tape, &cache, restore_through) {
                Ok(mut restored) => {
                    if want_battle_trace {
                        restored.sim.enable_battle_ai_trace();
                        restored.battle_trace = true;
                        restored.battle_traced_from = Some(restored.sim.tick);
                    }
                    job = Some(restored);
                }
                Err(error) => break (target, Err(error), None, false),
            }
        }
        let current = job.as_mut().unwrap();
        progress.tick.store(current.sim.tick, Relaxed);
        if current.sim.tick == target {
            let step_review = trace_from.map(|_| std::mem::take(&mut current.step_review));
            let traced_battle = current.battle_trace;
            break (target, job.take().unwrap().finish(tape, &mut cache), step_review, traced_battle);
        }
        let trace_step = trace_from.is_some_and(|start| current.sim.tick >= start);
        if trace_step || current.trace_actor.is_some() {
            current.trace_actor = super::locomotion::trace_training_walker(
                &mut current.sim, current.trace_actor, trace_step,
            );
        }
        if trace_step {
            current.traced_from.get_or_insert(current.sim.tick);
        } else if current.traced_from.take().is_some() {
            current.step_review = Default::default();
        }
        if let Err(error) = current.step(tape) {
            break (target, Err(error), None, false);
        }
        if trace_step {
            current.step_review.observe(&current.sim);
        }
        if current.sim.tick < target && current.sim.tick % CACHE_INTERVAL == 0 {
            cache.remember(current);
        }
    };
    Some(SeekReply {
        target,
        cache,
        scene,
        step_review,
        battle_trace,
    })
}

#[derive(Clone, Copy)]
pub(super) enum TrainingStart {
    First,
    Last,
    Compare { elapsed: u32, trace: bool, supports: bool },
}

#[derive(Default)]
pub struct Replay {
    pub recording: bool,
    pub playing: bool,
    play_next: usize,
    pub tape: Option<Arc<Tape>>,
    seek_task: Option<SeekTask>,
    prepared: Option<SeekReply>,
    cache: SeekCache,
    pub position: Option<u32>,
    pub target: Option<u32>,
    opened: Option<std::path::PathBuf>,
    live: Option<LivePlayback>,
    seek_support_trace: bool,
    seek_battle_trace: bool,
    pub(super) comparison_pause: bool,
    pub(super) step_review: Option<super::locomotion::StepReview>,
}

#[derive(Default)]
struct LivePlayback {
    waiting: bool,
    sealed: bool,
}

impl Replay {
    pub(super) fn begin_live(&mut self) {
        self.live = Some(LivePlayback::default());
    }

    pub(super) fn live_progress(
        &mut self, tick: u32, end_hash: Option<u64>, commands: Option<&[u8]>,
        tactic_switches: Option<&[[u32; 3]]>,
    ) -> Result<(), String> {
        use sim_core::blast::battle::{commands::Command, Order};
        let Some(live) = self.live.as_mut().filter(|live| !live.sealed) else {
            return Ok(());
        };
        let Some(tape) = self.tape.as_mut().and_then(Arc::get_mut) else {
            return Ok(());
        };
        if tick < tape.end || tick == tape.end && end_hash.is_none() {
            return Ok(());
        }
        match (&mut tape.tactics, tactic_switches) {
            (None, None) => {}
            (Some(tactics), Some(switches)) if commands.is_none() => {
                if !tactics.update_live(switches, tape.start, tape.end, tick) {
                    return Err("Смена тактики не совпадает с записью".into());
                }
            }
            _ => return Err("Трансляция не содержит истории тактики для этой записи".into()),
        }
        if let Some(commands) = commands {
            let records = sim_core::range_replay::decode_live_commands(commands, tape.start, tick)
                .filter(|records| records.starts_with(&tape.records) && records[tape.records.len()..].iter().all(|record| {
                    record.assigned_tick >= tape.end && matches!(record.command,
                        Command::Order { actor: 0, order: Order::Move, destination: Some(_) }
                        | Command::Order { actor: 0, order: Order::Pilot { fire: false, .. }, destination: None }
                    )
                }))
                .ok_or("Команды трансляции не совпадают с записью")?;
            tape.records = records;
        }
        tape.end = tick;
        if let Some(hash) = end_hash {
            tape.end_hash = hash;
            live.sealed = true;
        }
        Ok(())
    }

    pub(super) fn live_waiting(&self) -> bool {
        self.live.as_ref().is_some_and(|live| live.waiting)
    }

    pub(super) fn live_unsealed(&self) -> bool {
        self.live.as_ref().is_some_and(|live| !live.sealed)
    }

    pub(super) fn pause_live(&mut self) {
        if let Some(live) = &mut self.live {
            live.waiting = false;
        }
    }

    pub fn observe_tick(&mut self, tick: u32) {
        if self.recording {
            if let Some(t) = self.tape.as_mut().and_then(Arc::get_mut) {
                t.end = tick;
            }
        }
    }
    pub fn start(&mut self, sim: &mut BlastRange) -> Result<(), String> {
        if self.recording {
            return Err("Запись уже идёт".into());
        }
        let bytes = sim.snapshot();
        if bytes.len() > MAX_SNAPSHOT {
            return Err("Начальный снимок превышает лимит 128 МиБ".into());
        }
        sim.start_command_capture(MAX_COMMANDS)
            .map_err(str::to_string)?;
        self.cancel();
        self.cache = SeekCache::new(bytes.len());
        self.tape = Some(Arc::new(Tape {
            snapshot: bytes,
            config: sim.config,
            start: sim.tick,
            end: sim.tick,
            records: Vec::new(),
            tactics: None, end_hash: 0,
        }));
        self.recording = true;
        self.playing = false;
        self.position = None;
        self.target = None;
        self.opened = None;
        self.live = None;
        Ok(())
    }
    pub fn stop(&mut self, sim: &mut BlastRange) -> Result<(), String> {
        if !self.recording {
            return Err("Запись не запущена".into());
        }
        self.recording = false;
        self.playing = false;
        let trace = sim
            .finish_command_capture()
            .ok_or("Журнал записи потерян")?;
        if !trace.complete() {
            self.tape = None;
            return Err("Запись превышает лимит команд и не может быть воспроизведена".into());
        }
        let tape = self.tape.as_mut().and_then(Arc::get_mut).ok_or("Начальный снимок потерян")?;
        if trace
            .records
            .iter()
            .any(|r| r.producer == Producer::Player && r.phase != CommandPhase::BetweenTicks)
        {
            self.tape = None;
            return Err("Запись содержит неподдерживаемую фазу команды".into());
        }
        tape.end = sim.tick;
        tape.end_hash = sim.state_hash();
        tape.records = trace
            .records
            .into_iter()
            .filter(|r| r.producer == Producer::Player)
            .collect();
        self.position = Some(sim.tick);
        self.target = None;
        Ok(())
    }
    pub fn bounds(&self) -> Option<(u32, u32)> {
        self.tape
            .as_ref()
            .filter(|_| !self.recording)
            .map(|t| (t.start, t.end))
    }
    pub fn can_play(&self) -> bool {
        self.target.is_none()
            && self.bounds().zip(self.position).is_some_and(|((_, end), at)| at < end)
    }
    pub fn seek(&mut self, tick: u32) -> Result<(), String> {
        self.seek_with_traces(tick, false, false)
    }

    #[cfg(test)]
    pub(super) fn seek_with_support_trace(&mut self, tick: u32, trace: bool) -> Result<(), String> {
        self.seek_with_traces(tick, trace, false)
    }

    pub(super) fn seek_with_traces(
        &mut self,
        tick: u32,
        support_trace: bool,
        battle_trace: bool,
    ) -> Result<(), String> {
        if self.live_unsealed() {
            return Err("Перемотка доступна после завершения попытки".into());
        }
        if self.recording {
            return Err("Сначала остановите запись".into());
        }
        self.playing = false;
        let tape = self.tape.as_ref().ok_or("Нет записи")?;
        let target = tick.clamp(tape.start, tape.end);
        self.seek_support_trace = support_trace;
        self.seek_battle_trace = battle_trace;
        if let Some(task) = &self.seek_task {
            task.progress.support_trace.store(support_trace, Relaxed);
            task.progress.battle_trace.store(battle_trace, Relaxed);
            task.progress.target.store(u64::from(target), Relaxed);
            self.target = Some(target);
            return Ok(());
        }
        if !support_trace
            && !battle_trace
            && self.prepared.as_ref().is_some_and(|reply| reply.target == target)
        {
            return Ok(());
        }
        self.launch_seek(target)
    }

    fn launch_seek(&mut self, target: u32) -> Result<(), String> {
        self.prepared = None;
        self.target = None;
        let tape = Arc::clone(self.tape.as_ref().ok_or("Нет записи")?);
        let progress = Arc::new(SeekProgress::new(tape.start, target));
        progress.support_trace.store(self.seek_support_trace, Relaxed);
        progress.battle_trace.store(self.seek_battle_trace, Relaxed);
        let worker_progress = Arc::clone(&progress);
        let idle_cache = SeekCache {
            enabled: self.cache.enabled,
            ..default()
        };
        let cache = std::mem::replace(&mut self.cache, idle_cache);
        let (send, receive) = mpsc::channel();
        std::thread::Builder::new()
            .name("replay-seek".into())
            .spawn(move || {
                if let Some(reply) = seek_in_background(&tape, cache, &worker_progress) {
                    let _ = send.send(reply);
                }
            })
            .map_err(|error| error.to_string())?;
        self.seek_task = Some(SeekTask {
            progress,
            result: Mutex::new(receive),
        });
        self.target = Some(target);
        Ok(())
    }

    pub fn advance(&mut self) -> Result<Option<(BlastRange, fire::Effects)>, String> {
        let reply = if let Some(reply) = self.prepared.take() {
            reply
        } else if let Some(task) = &mut self.seek_task {
            match task.result.get_mut().unwrap().try_recv() {
                Ok(reply) => reply,
                Err(TryRecvError::Empty) => return Ok(None),
                Err(TryRecvError::Disconnected) => {
                    self.cancel();
                    return Err("Не удалось завершить перемотку записи".into());
                }
            }
        } else {
            return Ok(None);
        };
        self.seek_task = None;
        self.cache = reply.cache;
        let expects_review = self.seek_support_trace && self.tape.as_ref().is_some_and(|tape| reply.target > tape.start);
        if self.target != Some(reply.target)
            || reply.scene.is_ok()
                && (reply.step_review.is_some() != expects_review
                    || (self.seek_battle_trace && !reply.battle_trace))
        {
            // A new click can arrive after the worker has sent its result.
            // Reuse the cache without installing the superseded scene.
            if let Some(target) = self.target {
                self.launch_seek(target)?;
            }
            return Ok(None);
        }
        self.target = None;
        let scene = reply.scene?;
        self.step_review = reply.step_review;
        self.position = Some(reply.target);
        Ok(Some(scene))
    }
    pub fn cancel(&mut self) {
        self.seek_task = None;
        self.prepared = None;
        self.target = None;
        self.step_review = None;
    }
    pub fn leave(&mut self) {
        self.cancel();
        self.playing = false;
        self.position = None;
        self.live = None;
    }
    pub fn play(&mut self, sim: &BlastRange) -> Result<(), String> {
        if self.recording || self.target.is_some() {
            return Err("Сначала остановите запись и дождитесь перемотки".into());
        }
        let tape = self.tape.as_ref().ok_or("Нет записи")?;
        if self.position != Some(sim.tick) {
            return Err("Сначала выберите тик записи ползунком".into());
        }
        if sim.tick >= tape.end {
            if let Some(live) = self.live.as_mut().filter(|live| !live.sealed) {
                live.waiting = true;
                self.playing = false;
                return Ok(());
            }
            return Err("Достигнут конец записи: выберите более ранний тик".into());
        }
        self.play_next = tape.records.partition_point(|r| r.assigned_tick < sim.tick);
        self.pause_live();
        self.playing = true;
        Ok(())
    }
    pub fn before_tick(&mut self, sim: &mut BlastRange) -> Result<(), String> {
        let tape = self.tape.as_ref().ok_or("Запись потеряна")?;
        tape.apply_tactics(sim);
        while let Some(r) = tape
            .records
            .get(self.play_next)
            .filter(|r| r.assigned_tick == sim.tick)
        {
            let outcome = sim.execute_command(r.command);
            if outcome != r.outcome {
                self.playing = false;
                return Err(format!("Команда на тике {} воспроизведена иначе", sim.tick));
            }
            self.play_next += 1;
        }
        Ok(())
    }
    pub fn after_tick(&mut self, sim: &mut BlastRange) -> Result<bool, String> {
        let end = self.tape.as_ref().ok_or("Запись потеряна")?.end;
        self.position = Some(sim.tick);
        if sim.tick < end {
            return Ok(false);
        }
        if let Some(live) = self.live.as_mut().filter(|live| !live.sealed) {
            live.waiting = true;
            self.playing = false;
            return Ok(false);
        }
        self.before_tick(sim)?;
        self.playing = false;
        self.live = None;
        if sim.state_hash() != self.tape.as_ref().unwrap().end_hash {
            return Err(TERMINAL_STATE_MISMATCH.into());
        }
        Ok(true)
    }
    pub fn save(&mut self) -> Result<String, String> {
        self.save_in(std::path::Path::new("out/material-lab/recordings"))
    }
    fn save_in(&mut self, dir: &std::path::Path) -> Result<String, String> {
        if self.live_unsealed() {
            return Err("Сохранение доступно после завершения попытки".into());
        }
        if self.recording {
            return Err("Сначала остановите запись".into());
        }
        let tape = self.tape.as_ref().ok_or("Нет записи")?;
        let bytes = tape.encode();
        if bytes.len() > MAX_FILE {
            return Err("Файл записи превышает 192 МиБ".into());
        }
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_millis();
        for suffix in 0..1000 {
            let path = dir.join(format!("{now:020}-{suffix:03}.rtsr"));
            let temp = path.with_extension("tmp");
            if path.exists() {
                continue;
            }
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)
            {
                Ok(mut f) => {
                    if let Err(e) = f.write_all(&bytes) {
                        drop(f);
                        let _ = std::fs::remove_file(&temp);
                        return Err(e.to_string());
                    }
                    drop(f);
                    if let Err(e) = std::fs::rename(&temp, &path) {
                        let _ = std::fs::remove_file(&temp);
                        return Err(e.to_string());
                    }
                    self.opened = Some(path.clone());
                    return Ok(path.display().to_string());
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("Не удалось выбрать имя файла записи".into())
    }
    pub fn open(&mut self, delta: i32) -> Result<String, String> {
        self.open_in(std::path::Path::new("out/material-lab/recordings"), delta)
    }
    fn open_in(&mut self, dir: &std::path::Path, delta: i32) -> Result<String, String> {
        if self.recording {
            return Err("Сначала остановите запись".into());
        }
        let mut paths: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|v| v == "rtsr"))
            .collect();
        paths.sort();
        if paths.is_empty() {
            return Err("Сохранённые записи не найдены".into());
        }
        let current = self
            .opened
            .as_ref()
            .and_then(|p| paths.iter().position(|v| v == p))
            .unwrap_or(paths.len() - 1);
        let index = if delta == 0 {
            paths.len() - 1
        } else {
            (current as i64 + i64::from(delta)).clamp(0, (paths.len() - 1) as i64) as usize
        };
        let path = paths.swap_remove(index);
        self.open_file(&path)
    }
    fn open_file(&mut self, path: &std::path::Path) -> Result<String, String> {
        if self.recording {
            return Err("Сначала остановите запись".into());
        }
        self.open_prepared(PreparedFile::load(path, None, None)?)
    }
    pub(super) fn prepare_training(
        path: &std::path::Path,
        checksum: Option<u64>,
        sha256: Option<[u8; 32]>,
        start: TrainingStart,
    ) -> Result<Self, String> {
        let file = PreparedFile::load(path, checksum, sha256)?;
        let tick = match start {
            TrainingStart::First => file.tape.start,
            TrainingStart::Last => file.tape.end,
            TrainingStart::Compare { elapsed, .. } => file.tape.start.saturating_add(elapsed).min(file.tape.end),
        };
        // The F9 loader is already on a background worker. Deliver the first
        // prepared scene with the tape so prefetch also covers its restore.
        let progress = SeekProgress::new(file.tape.start, tick);
        progress.battle_trace.store(matches!(start, TrainingStart::Compare { trace: true, .. }), Relaxed);
        progress.support_trace.store(matches!(start, TrainingStart::Compare { supports: true, .. }), Relaxed);
        let cache = SeekCache::new(file.tape.snapshot.len());
        let prepared = seek_in_background(&file.tape, cache, &progress).ok_or("Перемотка отменена")?;
        if let Err(error) = &prepared.scene {
            return Err(error.clone());
        }
        let mut replay = Self::default();
        replay.open_prepared(file)?;
        replay.target = Some(tick);
        replay.prepared = Some(prepared);
        replay.seek_support_trace = progress.support_trace.load(Relaxed);
        replay.seek_battle_trace = progress.battle_trace.load(Relaxed);
        replay.comparison_pause = matches!(start, TrainingStart::Compare { .. });
        Ok(replay)
    }
    fn open_prepared(&mut self, file: PreparedFile) -> Result<String, String> {
        if self.recording {
            return Err("Сначала остановите запись".into());
        }
        self.cancel();
        self.cache = SeekCache::new(file.tape.snapshot.len());
        self.tape = Some(Arc::new(file.tape));
        self.playing = false;
        self.position = None;
        self.target = None;
        let label = file.path.display().to_string();
        self.opened = Some(file.path);
        self.live = None;
        self.comparison_pause = false;
        Ok(label)
    }
    /// Play the existing tape on a matching loaded world, using the normal
    /// before_tick/after_tick command and final-hash checks.
    pub(super) fn play_loaded(&mut self, path: &std::path::Path, sim: &mut BlastRange) -> Result<(), String> {
        self.open_file(path)?;
        let tape = self.tape.as_ref().ok_or("Нет записи")?;
        let initial = BlastRange::restore(tape.config, &tape.snapshot).ok_or("Не удалось восстановить снимок записи")?;
        if initial.state_hash() != sim.state_hash() || initial.tick != sim.tick {
            return Err("Загруженный мир не совпадает с началом записи".into());
        }
        self.position = Some(sim.tick);
        if sim.tick == tape.end {
            self.play_next = tape.records.partition_point(|r| r.assigned_tick < sim.tick);
            self.before_tick(sim)?;
            self.playing = false;
            self.live = None;
            if sim.state_hash() != self.tape.as_ref().unwrap().end_hash {
                return Err(TERMINAL_STATE_MISMATCH.into());
            }
            println!("REPLAY_COMPLETE tick={} state_hash={}", sim.tick, sim.state_hash());
            return Ok(());
        }
        self.play(sim)
    }
    pub fn text(&self, tick: u32) -> String {
        if self.recording {
            return format!(
                "• Запись · тик {} · остановите запись для просмотра",
                self.tape.as_ref().map_or(tick, |t| t.end)
            );
        }
        let Some((a, b)) = self.bounds() else {
            return "Запись отсутствует".into();
        };
        if let Some(target) = self.target {
            let progress = self.seek_task.as_ref().map_or(target, |task| task.progress.tick.load(Relaxed));
            format!(
                "Перемотка: {} › {target} · {}…{}",
                progress,
                a,
                b
            )
        } else {
            format!(
                "{}Тик {} / {} · начало {}",
                if self.playing { "› " } else { "" },
                self.position.unwrap_or(tick),
                b,
                a
            )
        }
    }
}

#[derive(Component)]
pub struct Track;
#[derive(Component)]
pub struct Fill;

pub(super) fn fill_gradient(width: Val) -> BackgroundGradient {
    // Two stops at the same point draw a sharp edge without resizing the node.
    BackgroundGradient::from(LinearGradient {
        angle: LinearGradient::TO_RIGHT,
        stops: vec![
            ColorStop::percent(theme::ACCENT, 0.),
            ColorStop::new(theme::ACCENT, width),
            ColorStop::new(Color::NONE, width),
            ColorStop::percent(Color::NONE, 100.),
        ],
        ..default()
    })
}
pub(super) fn tick_at(a: u32, b: u32, x: f32) -> u32 {
    a + ((b - a) as f64 * x.clamp(0.0, 1.0) as f64).round() as u32
}
pub fn track(p: &mut ChildSpawnerCommands, f: &TextFont) {
    p.spawn((
        Text::new("Позиция по тикам"),
        f.clone(),
        TextColor(theme::MUTED),
    ));
    timeline_track(p);
}
pub fn timeline_track(p: &mut ChildSpawnerCommands) {
    p.spawn((
        Button,
        Track,
        bevy::ui::RelativeCursorPosition::default(),
        Node {
            width: percent(100),
            height: px(12),
            border: UiRect::all(px(1)),
            ..default()
        },
        BackgroundColor(panel::theme::PANEL_GLASS),
        BorderColor::all(theme::FRAME),
    ))
    .with_children(|p| {
        p.spawn((
            Fill,
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(0),
                top: px(3),
                bottom: px(3),
                ..default()
            },
            fill_gradient(percent(0)),
            Pickable::IGNORE,
        ));
    });
}
pub fn input(
    mut lab: ResMut<Laboratory>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    tracks: Query<(Entity, &Interaction, &bevy::ui::RelativeCursorPosition), With<Track>>,
    mut fills: Query<&mut BackgroundGradient, With<Fill>>,
    mut drag: Local<Option<(Entity, u32)>>,
) {
    if !lab.active() || lab.training_open && lab.training_sample.is_none() {
        *drag = None;
        if lab.training_watch.scrubbing {
            lab.training_watch.scrubbing = false;
        }
        return;
    }
    if keys.just_pressed(KeyCode::KeyL)
        && lab.training_sample.as_ref().is_some_and(|sample| !sample.archived())
    {
        keys.reset(KeyCode::KeyL);
        lab.training_watch.command = Some(super::training::WatchAction::Latest);
    }
    let mut scrubbing = false;
    if lab.replay.live_unsealed() {
        *drag = None;
    }
    let width = if let Some((a, b)) = lab.replay.bounds() {
        if !lab.replay.live_unsealed() && drag.is_none() && mouse.just_pressed(MouseButton::Left) {
            *drag = tracks.iter().find_map(|(entity, interaction, cursor)| {
                if *interaction != Interaction::Pressed {
                    return None;
                }
                // Bevy normalizes node coordinates around its center.
                cursor.normalized.map(|p| (entity, tick_at(a, b, p.x + 0.5)))
            });
        }
        if let Some((entity, tick)) = drag.as_mut() {
            if let Some(p) = tracks.get(*entity).ok().and_then(|(_, _, cursor)| cursor.normalized) {
                *tick = tick_at(a, b, p.x + 0.5);
            }
        }
        if !mouse.pressed(MouseButton::Left) {
            if let Some((_, tick)) = drag.take().filter(|_| mouse.just_released(MouseButton::Left)) {
                lab.constructor.pending.push(LabAction::ReplaySeek(tick));
                // The action system will apply the seek on the next frame.
                scrubbing = true;
            }
        }
        scrubbing |= drag.is_some();
        let at = drag.map(|(_, tick)| tick)
            .or(lab.replay.target)
            .or(lab.replay.position)
            .unwrap_or(a)
            .clamp(a, b);
        let pct = if b > a {
            100.0 * (at - a) as f32 / (b - a) as f32
        } else {
            0.0
        };
        percent(pct)
    } else {
        *drag = None;
        percent(0)
    };
    if lab.training_watch.scrubbing != scrubbing {
        lab.training_watch.scrubbing = scrubbing;
    }
    for mut paint in &mut fills {
        if matches!(&*paint.0, [Gradient::Linear(line)]
            if line.stops.get(1).is_some_and(|stop| stop.point == width))
        {
            continue;
        }
        *paint = fill_gradient(width);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_seek_restores_the_same_recent_support_decision_as_playback() {
        use sim_core::blast::battle::Order;
        use sim_core::blast::walking_arenas::{
            materialize_arena_for_snapshot, setup_surface_case_unissued, EngineSurface,
        };
        use super::super::locomotion::{trace_training_walker, StepReview};

        let surface = EngineSurface::RockyBoulders;
        let (mut sim, goal) = setup_surface_case_unissued(surface, modding::range::RangeUnitKind::Strider);
        materialize_arena_for_snapshot(&mut sim, surface);
        assert!(sim.battle_order(0, Order::Move, Some(goal)));
        let mut replay = Replay::default();
        replay.start(&mut sim).unwrap();

        let mut actor = None;
        let mut expected = None;
        let mut play_review = StepReview::default();
        let start = sim.tick;
        // Find a quiet frame immediately after an observed decision.
        for _ in 0..144 {
            actor = trace_training_walker(&mut sim, actor, true);
            sim.step();
            play_review.observe(&sim);
            let mut last_tick = StepReview::default();
            last_tick.observe(&sim);
            let text = play_review.text(&sim, start, None);
            if text.contains("Нога") && !last_tick.text(&sim, start, None).contains("Нога") {
                let (_, event) = play_review.event_at_for(sim.tick, None).unwrap();
                let leg = Some(event.leg);
                let focused = play_review.text(&sim, start, leg);
                assert!(focused.starts_with(&format!("Нога {} из", event.leg + 1)));
                assert!(!focused.contains("Поиск по шагоходу"));
                expected = Some((sim.tick, sim.state_hash(), text, leg, focused));
                break;
            }
        }
        let (tick, hash, text, leg, focused) = expected.expect("walking course should have a quiet frame after a decision");
        sim.step();
        replay.stop(&mut sim).unwrap();

        replay.seek(tick).unwrap();
        let ordinary = finish(&mut replay);
        assert_eq!(ordinary.state_hash(), hash);
        assert!(ordinary.units[0].motion.anchor_trace().is_none());

        // The cached tick alone contains no diagnostics from earlier frames.
        replay.seek_with_support_trace(tick, true).unwrap();
        let traced = finish(&mut replay);
        assert_eq!(traced.state_hash(), hash);
        let review = replay.step_review.take().unwrap();
        assert_eq!(review.text(&traced, start, None), text);
        assert_eq!(review.text(&traced, start, leg), focused);
    }

    #[test]
    fn live_replay_waits_at_the_worker_tick_and_verifies_the_seal() {
        let mut world = sim();
        let start = world.tick;
        let mut replay = Replay {
            tape: Some(Arc::new(Tape {
                config: world.config, snapshot: world.snapshot(), start, end: start,
                records: Vec::new(), tactics: None, end_hash: world.state_hash(),
            })),
            position: Some(start),
            ..Replay::default()
        };
        replay.begin_live();
        replay.play(&world).unwrap();
        assert!(replay.live_waiting() && !replay.playing);
        assert!(replay.seek(start).is_err());
        assert!(replay.save_in(std::path::Path::new("unused")).is_err());

        replay.live_progress(start + 1, None, None, None).unwrap();
        assert!(replay.live_waiting() && replay.can_play());
        replay.play(&world).unwrap();
        world.step();
        assert!(!replay.after_tick(&mut world).unwrap());
        assert!(replay.live_waiting() && !replay.playing);

        let mut final_world = BlastRange::restore(world.config, &world.snapshot()).unwrap();
        final_world.step();
        replay.live_progress(start + 2, Some(final_world.state_hash()), None, None).unwrap();
        replay.play(&world).unwrap();
        world.step();
        assert!(replay.after_tick(&mut world).unwrap());
        assert!(!replay.live_unsealed());
        assert_eq!(world.state_hash(), final_world.state_hash());
    }

    #[test]
    fn live_walking_commands_arrive_before_the_playhead_moves() {
        use sim_core::blast::battle::{commands::Command, Order};
        use sim_core::range_replay::encode_live_commands;
        let mut world = sim();
        let start = world.tick;
        let snapshot = world.snapshot();
        let mut producer = BlastRange::restore(world.config, &snapshot).unwrap();
        let mut replay = Replay {
            tape: Some(Arc::new(Tape {
                config: world.config, snapshot, start, end: start,
                records: Vec::new(), tactics: None, end_hash: world.state_hash(),
            })),
            position: Some(start),
            ..Replay::default()
        };
        replay.begin_live();
        replay.play(&world).unwrap();
        producer.start_command_capture(2).unwrap();

        let order = |x| Command::Order { actor: 0, order: Order::Move, destination: Some([x, 20]) };
        producer.execute_command(order(10));
        producer.step();
        let first = encode_live_commands(producer.captured_commands().unwrap());
        assert!(replay.live_progress(start + 1, None, Some(&first[..first.len() - 1]), None).is_err());
        assert_eq!(replay.bounds(), Some((start, start)));
        replay.live_progress(start + 1, None, Some(&first), None).unwrap();
        replay.play(&world).unwrap();
        replay.before_tick(&mut world).unwrap();
        world.step();
        assert!(!replay.after_tick(&mut world).unwrap());
        assert!(replay.live_waiting());

        producer.execute_command(order(30));
        producer.step();
        let seal = encode_live_commands(producer.captured_commands().unwrap());
        let mut rewritten = seal.clone();
        rewritten[4] ^= 1;
        assert!(replay.live_progress(start + 2, Some(producer.state_hash()), Some(&rewritten), None).is_err());
        replay.live_progress(start + 2, Some(producer.state_hash()), Some(&seal), None).unwrap();
        replay.play(&world).unwrap();
        replay.before_tick(&mut world).unwrap();
        world.step();
        assert!(replay.after_tick(&mut world).unwrap());
        assert_eq!(replay.tape.as_ref().unwrap().records, producer.captured_commands().unwrap());
    }

    fn sim() -> BlastRange {
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../../../data/explosion.ron"))
                .unwrap();
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/range-cover.ron")).unwrap();
        layout.blocks.clear();
        layout.units.clear();
        layout.shields.clear();
        layout.course = None;
        layout.laboratory = true;
        let mut sim = BlastRange::with_layout(config, layout).unwrap();
        sim.set_physics_workers(1);
        sim.set_navigation_workers(1);
        sim
    }
    #[test]
    fn slider_reaches_endpoints_and_every_tick() {
        assert_eq!(tick_at(10, 110, -1.0), 10);
        assert_eq!(tick_at(10, 110, 2.0), 110);
        for i in 0..=100 {
            assert_eq!(tick_at(10, 110, i as f32 / 100.0), 10 + i);
        }
    }
    fn finish(replay: &mut Replay) -> BlastRange {
        finish_with_effects(replay).0
    }
    fn finish_with_effects(replay: &mut Replay) -> (BlastRange, fire::Effects) {
        let start = std::time::Instant::now();
        loop {
            if let Some(result) = replay.advance().unwrap() {
                return result;
            }
            assert!(start.elapsed().as_secs() < 5, "replay did not finish");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    #[test]
    fn recording_restores_each_tick_with_commands_and_terminal_edit() {
        let mut sim = sim();
        let mut replay = Replay::default();
        replay.start(&mut sim).unwrap();
        let mut hashes = vec![sim.state_hash()];
        for tick in 0..8 {
            if tick == 1 || tick == 4 {
                assert!(sim
                    .execute_command(Command::Sculpt {
                        at: [100 + tick, 25, 100],
                        edge: 1,
                        material: 11,
                        erase: false
                    })
                    .accepted());
            }
            sim.step();
            hashes.push(sim.state_hash());
        }
        assert!(sim
            .execute_command(Command::Sculpt {
                at: [105, 25, 102],
                edge: 1,
                material: 10,
                erase: false
            })
            .accepted());
        let end = sim.state_hash();
        replay.stop(&mut sim).unwrap();
        for tick in [0, 1, 3, 5, 7] {
            replay.seek(tick).unwrap();
            let restored = finish(&mut replay);
            assert_eq!(restored.tick, tick);
            assert_eq!(restored.state_hash(), hashes[tick as usize]);
        }
        replay.seek(8).unwrap();
        assert_eq!(finish(&mut replay).state_hash(), end);
        replay.seek(2).unwrap();
        assert_eq!(finish(&mut replay).state_hash(), hashes[2]);
        let bytes = replay.tape.as_ref().unwrap().encode();
        let decoded = Tape::decode(&bytes).expect("portable recording");
        let mut loaded = Replay {
            tape: Some(Arc::new(decoded)),
            ..Default::default()
        };
        loaded.seek(8).unwrap();
        assert_eq!(finish(&mut loaded).state_hash(), end);
        loaded.seek(3).unwrap();
        assert_eq!(finish(&mut loaded).state_hash(), hashes[3]);
        loaded.seek(2).unwrap();
        let mut played = finish(&mut loaded);
        loaded.play(&played).unwrap();
        while loaded.playing {
            loaded.before_tick(&mut played).unwrap();
            played.step();
            loaded.after_tick(&mut played).unwrap();
        }
        assert_eq!(played.state_hash(), end);
        let mut damaged = bytes.clone();
        damaged[20] ^= 1;
        assert!(Tape::decode(&damaged).is_none());
        assert!(Tape::decode(&bytes[..bytes.len() - 1]).is_none());
    }
    #[test]
    fn missing_and_running_recordings_cannot_seek() {
        let mut r = Replay::default();
        assert!(r.seek(0).is_err());
        let mut sim = sim();
        r.start(&mut sim).unwrap();
        assert!(r.seek(0).is_err());
        r.stop(&mut sim).unwrap();
        assert_eq!(r.bounds(), Some((0, 0)));
    }

    #[test]
    fn loaded_recording_requires_matching_snapshot_and_replays_real_commands() {
        let mut original = sim();
        let initial = original.snapshot();
        let mut recorded = Replay::default();
        recorded.start(&mut original).unwrap();
        let mut comparable_hash = 0;
        for tick in 0..8 {
            if tick == 3 {
                assert!(original.execute_command(Command::Sculpt {
                    at: [105, 25, 102], edge: 1, material: 10, erase: false,
                }).accepted());
            }
            original.step();
            if original.tick == 5 {
                comparable_hash = original.state_hash();
            }
        }
        recorded.stop(&mut original).unwrap();
        let bytes = recorded.tape.as_ref().unwrap().encode();
        let path = std::env::temp_dir().join(format!("rts-loaded-replay-{}.rtsr", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        let mut replay = Replay::default();
        let published = u64::from_le_bytes(bytes[bytes.len() - 8..].try_into().unwrap());
        assert!(PreparedFile::load(&path, Some(published ^ 1), None).is_err());
        assert!(PreparedFile::load(&path, None, Some([0; 32])).is_err());
        let digest = super::super::replay_digest::sha256(&bytes);
        let mut comparison = Replay::prepare_training(&path, Some(published), Some(digest),
            TrainingStart::Compare { elapsed: 5, trace: true, supports: false }).unwrap();
        let aligned = finish(&mut comparison);
        assert!(comparison.comparison_pause && !comparison.playing);
        assert_eq!((aligned.tick, aligned.state_hash()), (5, comparable_hash));
        let mut shorter = Replay::prepare_training(&path, Some(published), Some(digest),
            TrainingStart::Compare { elapsed: 25, trace: true, supports: false }).unwrap();
        let aligned = finish(&mut shorter);
        assert_eq!((aligned.tick, aligned.state_hash()), (8, original.state_hash()));
        replay.open_prepared(PreparedFile::load(&path, Some(published), Some(digest)).unwrap()).unwrap();
        assert!(replay.play_loaded(&path, &mut original).is_err(), "a different tick/world must be rejected");
        let mut loaded = BlastRange::restore(original.config, &initial).unwrap();
        loaded.set_navigation_workers(2);
        loaded.set_physics_workers(2);
        replay.play_loaded(&path, &mut loaded).unwrap();
        while replay.playing {
            replay.before_tick(&mut loaded).unwrap();
            loaded.step();
            replay.after_tick(&mut loaded).unwrap();
        }
        assert_eq!(loaded.state_hash(), original.state_hash());
        assert_eq!(loaded.tick, 8);
        let mut broken = bytes;
        broken[20] ^= 1;
        std::fs::write(&path, broken).unwrap();
        assert!(replay.play_loaded(&path, &mut loaded).is_err(), "checksum is mandatory");
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn replay_preserves_weapon_changes_and_live_stream_commands() {
        use sim_core::blast::battle::commands::GunCommand;
        let mut sim = sim();
        sim.execute_command(Command::Gun(GunCommand::Control));
        let mut r = Replay::default();
        r.start(&mut sim).unwrap();
        let laser =
            ExplosionConfig::from_ron(include_str!("../../../../../../data/laser.ron")).unwrap();
        assert!(sim
            .execute_command(Command::ConfigureWeapon { config: laser })
            .accepted());
        assert!(sim
            .execute_command(Command::Gun(GunCommand::LabStream {
                origin: [100, 40, 100],
                target: [130, 40, 100],
                enabled: true
            }))
            .accepted());
        for _ in 0..5 {
            sim.step();
        }
        assert!(sim
            .execute_command(Command::Gun(GunCommand::LabStream {
                origin: [0; 3],
                target: [0; 3],
                enabled: false
            }))
            .accepted());
        for _ in 0..3 {
            sim.step();
        }
        let expected = sim.state_hash();
        r.stop(&mut sim).unwrap();
        let bytes = r.tape.as_ref().unwrap().encode();
        let tape = Arc::new(Tape::decode(&bytes).unwrap());
        let mut loaded = Replay {
            cache: SeekCache::new(tape.snapshot.len()),
            tape: Some(tape.clone()),
            ..Default::default()
        };
        loaded.seek(5).unwrap();
        let _ = finish(&mut loaded);
        assert!(loaded.cache.entries.iter().any(|entry| entry.tick == 5));
        assert_eq!(Job::restore(&tape, &loaded.cache, 7).unwrap().sim.tick, 5);
        loaded.seek(7).unwrap();
        let _ = finish(&mut loaded);
        assert_eq!(Job::restore(&tape, &loaded.cache, 8).unwrap().sim.tick, 7);
        loaded.seek(8).unwrap();
        assert_eq!(finish(&mut loaded).state_hash(), expected);
        loaded.seek(0).unwrap();
        let mut played = finish(&mut loaded);
        loaded.play(&played).unwrap();
        while loaded.playing {
            loaded.before_tick(&mut played).unwrap();
            played.step();
            loaded.after_tick(&mut played).unwrap();
        }
        assert_eq!(played.state_hash(), expected);
    }
    #[test]
    fn seek_retargets_pending_work_and_clears_cache_on_new_recording() {
        let mut sim = sim();
        let mut replay = Replay::default();
        replay.start(&mut sim).unwrap();
        for _ in 0..12 {
            sim.step();
        }
        replay.stop(&mut sim).unwrap();
        let progress = Arc::new(SeekProgress::new(0, 8));
        let tape = replay.tape.as_ref().unwrap();
        let stale = seek_in_background(tape, std::mem::take(&mut replay.cache), &progress).unwrap();
        let (send, receive) = mpsc::channel();
        assert!(send.send(stale).is_ok());
        replay.target = Some(8);
        replay.seek_task = Some(SeekTask { progress: Arc::clone(&progress), result: Mutex::new(receive) });
        replay.seek(10).unwrap();
        assert!(Arc::ptr_eq(&replay.seek_task.as_ref().unwrap().progress, &progress));
        assert!(replay.advance().unwrap().is_none());
        assert_eq!(finish(&mut replay).tick, 10);
        assert!(!replay.cache.entries.is_empty());
        replay.start(&mut sim).unwrap();
        assert!(replay.cache.entries.is_empty());
        replay.stop(&mut sim).unwrap();
    }
    #[test]
    fn underground_explosion_replays_physical_state_at_intermediate_ticks() {
        use sim_core::blast::battle::commands::GunCommand;
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../../../data/explosion.ron"))
                .unwrap();
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/range-cover.ron")).unwrap();
        layout.size = [128, 128, 128];
        layout.clear_min = [1, 1];
        layout.clear_max = [127, 127];
        layout.gun = [40, 24, 64];
        layout.gun_point = true;
        layout.target = [64, 16, 64];
        layout.blocks.clear();
        layout.units.clear();
        layout.shields.clear();
        layout.course = None;
        layout.laboratory = true;
        let mut sim = BlastRange::with_layout(config, layout).unwrap();
        sim.set_physics_workers(1);
        sim.set_navigation_workers(1);
        sim.execute_command(Command::Gun(GunCommand::Control));
        let mut replay = Replay::default();
        replay.start(&mut sim).unwrap();
        assert!(sim
            .execute_command(Command::Gun(GunCommand::Detonate { at: [64, 8, 64] }))
            .accepted());
        let mut effects = fire::Effects::default();
        effects.before(&sim);
        let mut states = vec![sim.state_hash()];
        let mut visuals = vec![effects.replay_counts()];
        let mut particles = vec![effects.replay_particles()];
        for _ in 0..8 {
            effects.before(&sim);
            sim.step();
            effects.capture(&sim);
            states.push(sim.state_hash());
            visuals.push(effects.replay_counts());
            particles.push(effects.replay_particles());
        }
        replay.stop(&mut sim).unwrap();
        assert!(
            visuals.iter().any(|v| v.0 > 0),
            "the scenario should create transient particles"
        );
        for tick in [1, 3, 6, 8] {
            replay.seek(tick).unwrap();
            let (restored, fx) = finish_with_effects(&mut replay);
            assert_eq!(restored.state_hash(), states[tick as usize]);
            assert_eq!(fx.replay_counts(), visuals[tick as usize]);
            assert_eq!(fx.replay_particles(), particles[tick as usize]);
        }
        let bytes = replay.tape.as_ref().unwrap().encode();
        let mut reopened = Replay {
            tape: Some(Arc::new(Tape::decode(&bytes).unwrap())),
            ..Default::default()
        };
        reopened.seek(6).unwrap();
        let (_, fx) = finish_with_effects(&mut reopened);
        assert_eq!(fx.replay_particles(), particles[6]);
    }
    #[test]
    fn recording_can_begin_after_the_simulation_has_started() {
        let mut sim = sim();
        for _ in 0..3 {
            sim.step();
        }
        let initial = sim.state_hash();
        let mut r = Replay::default();
        r.start(&mut sim).unwrap();
        assert!(sim
            .execute_command(Command::Sculpt {
                at: [100, 25, 100],
                edge: 1,
                material: 11,
                erase: false
            })
            .accepted());
        for _ in 0..2 {
            sim.step();
        }
        let end = sim.state_hash();
        r.stop(&mut sim).unwrap();
        assert_eq!(r.bounds(), Some((3, 5)));
        r.seek(3).unwrap();
        assert_eq!(finish(&mut r).state_hash(), initial);
        r.seek(5).unwrap();
        assert_eq!(finish(&mut r).state_hash(), end);
    }
    #[test]
    fn saved_recordings_have_unique_names_and_can_be_browsed() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("rts-vox-replay-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut sim = sim();
        let mut r = Replay::default();
        r.start(&mut sim).unwrap();
        r.stop(&mut sim).unwrap();
        let first = r.save_in(&dir).unwrap();
        let second = r.save_in(&dir).unwrap();
        assert_ne!(first, second);
        let mut loaded = Replay::default();
        assert_eq!(loaded.open_in(&dir, 0).unwrap(), second);
        assert_eq!(loaded.open_in(&dir, -1).unwrap(), first);
        assert_eq!(loaded.open_in(&dir, 1).unwrap(), second);
        loaded.seek(0).unwrap();
        assert_eq!(finish(&mut loaded).state_hash(), sim.state_hash());
        std::fs::remove_file(first).unwrap();
        std::fs::remove_file(second).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
