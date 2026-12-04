//! Local laboratory recording: one initial physical snapshot and ordered inputs.
//! Scrubbing replays in bounded chunks; it never modifies the recorded tape.
use super::*;
use sim_core::blast::battle::commands::{CommandPhase, Producer};
use sim_core::range_replay::{Tape, MAX_COMMANDS, MAX_FILE, MAX_SNAPSHOT};
use std::io::Write;

const STEPS_PER_FRAME: usize = 4;
// Seek checkpoints are only a transient acceleration, never part of the file.
const CACHE_BYTES: usize = 48 * 1024 * 1024;
const CACHE_COUNT: usize = 3;
const CACHE_INTERVAL: u32 = 240;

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
    target: u32,
    next: usize,
    effects: fire::Effects,
}
struct Cached {
    tick: u32,
    next: usize,
    config: ExplosionConfig,
    snapshot: Vec<u8>,
    effects: fire::Effects,
}
#[derive(Default)]
pub struct Replay {
    pub recording: bool,
    pub playing: bool,
    play_next: usize,
    pub tape: Option<Tape>,
    job: Option<Job>,
    cache: Vec<Cached>,
    cache_enabled: bool,
    pub position: Option<u32>,
    pub target: Option<u32>,
    opened: Option<std::path::PathBuf>,
}
impl Replay {
    pub fn observe_tick(&mut self, tick: u32) {
        if self.recording {
            if let Some(t) = &mut self.tape {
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
        self.cache_enabled = bytes.len() <= CACHE_BYTES;
        self.tape = Some(Tape {
            snapshot: bytes,
            config: sim.config,
            start: sim.tick,
            end: sim.tick,
            records: Vec::new(),
            end_hash: 0,
        });
        self.recording = true;
        self.playing = false;
        self.job = None;
        self.cache.clear();
        self.position = None;
        self.target = None;
        self.opened = None;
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
        let tape = self.tape.as_mut().ok_or("Начальный снимок потерян")?;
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
        self.job = None;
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
        if self.recording {
            return Err("Сначала остановите запись".into());
        }
        self.playing = false;
        let tape = self.tape.as_ref().ok_or("Нет записи")?;
        let target = tick.clamp(tape.start, tape.end);
        if let Some(job) = self.job.as_mut().filter(|j| j.sim.tick <= target) {
            job.target = target;
            self.target = Some(target);
            return Ok(());
        }
        let cached = self
            .cache
            .iter()
            .filter(|c| c.tick <= target)
            .max_by_key(|c| c.tick);
        let (config, snapshot, next, mut effects) = cached.map_or_else(
            || {
                (
                    tape.config,
                    tape.snapshot.as_slice(),
                    0,
                    fire::Effects::default(),
                )
            },
            |c| (c.config, c.snapshot.as_slice(), c.next, c.effects.clone()),
        );
        let mut sim =
            BlastRange::restore(config, snapshot).ok_or("Не удалось восстановить снимок записи")?;
        sim.set_physics_workers(1);
        sim.set_navigation_workers(1);
        effects.before(&sim);
        self.job = Some(Job {
            sim,
            target,
            next,
            effects,
        });
        self.target = Some(target);
        Ok(())
    }
    fn cache_job(&mut self, job: &Job) {
        if !self.cache_enabled || self.cache.iter().any(|c| c.tick == job.sim.tick) {
            return;
        }
        let snapshot = job.sim.snapshot();
        if snapshot.len() > CACHE_BYTES {
            self.cache.clear();
            self.cache_enabled = false;
            return;
        }
        while self.cache.len() >= CACHE_COUNT
            || self.cache.iter().map(|c| c.snapshot.len()).sum::<usize>() + snapshot.len()
                > CACHE_BYTES
        {
            self.cache.remove(0);
        }
        self.cache.push(Cached {
            tick: job.sim.tick,
            next: job.next,
            config: job.sim.config,
            snapshot,
            effects: job.effects.clone(),
        });
    }
    fn apply_at(job: &mut Job, tape: &Tape) -> Result<(), String> {
        while let Some(r) = tape
            .records
            .get(job.next)
            .filter(|r| r.assigned_tick == job.sim.tick)
        {
            let outcome = job.sim.execute_command(r.command);
            if outcome != r.outcome {
                return Err(format!(
                    "Команда на тике {} воспроизведена иначе: {:?} вместо {:?}",
                    job.sim.tick, outcome, r.outcome
                ));
            }
            job.next += 1;
        }
        Ok(())
    }
    pub fn advance(&mut self) -> Result<Option<(BlastRange, fire::Effects)>, String> {
        let Some(mut job) = self.job.take() else {
            return Ok(None);
        };
        let started = std::time::Instant::now();
        for _ in 0..STEPS_PER_FRAME {
            if job.sim.tick >= job.target {
                break;
            }
            Self::apply_at(&mut job, self.tape.as_ref().ok_or("Запись потеряна")?)?;
            job.effects.before(&job.sim);
            job.sim.step();
            job.effects.capture(&job.sim);
            if job.sim.tick < job.target && job.sim.tick % CACHE_INTERVAL == 0 {
                self.cache_job(&job);
            }
            if started.elapsed() >= std::time::Duration::from_millis(4) {
                break;
            }
        }
        if job.sim.tick < job.target {
            self.job = Some(job);
            return Ok(None);
        }
        // Commands submitted on the terminal tick are part of the stopped state.
        let tape = self.tape.as_ref().ok_or("Запись потеряна")?;
        if job.target == tape.end {
            Self::apply_at(&mut job, tape)?;
            if job.sim.state_hash() != tape.end_hash {
                self.target = None;
                return Err("Состояние последнего тика не совпало с записью".into());
            }
        } else if job.target > tape.start {
            self.cache_job(&job);
        }
        self.position = Some(job.target);
        self.target = None;
        Ok(Some((job.sim, job.effects)))
    }
    pub fn cancel(&mut self) {
        self.job = None;
        self.target = None;
    }
    pub fn leave(&mut self) {
        self.cancel();
        self.playing = false;
        self.position = None;
    }
    pub fn play(&mut self, sim: &BlastRange) -> Result<(), String> {
        if self.recording || self.job.is_some() {
            return Err("Сначала остановите запись и дождитесь перемотки".into());
        }
        let tape = self.tape.as_ref().ok_or("Нет записи")?;
        if self.position != Some(sim.tick) {
            return Err("Сначала выберите тик записи ползунком".into());
        }
        if sim.tick >= tape.end {
            return Err("Достигнут конец записи: выберите более ранний тик".into());
        }
        self.play_next = tape.records.partition_point(|r| r.assigned_tick < sim.tick);
        self.playing = true;
        Ok(())
    }
    pub fn before_tick(&mut self, sim: &mut BlastRange) -> Result<(), String> {
        let tape = self.tape.as_ref().ok_or("Запись потеряна")?;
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
        self.before_tick(sim)?;
        self.playing = false;
        if sim.state_hash() != self.tape.as_ref().unwrap().end_hash {
            return Err("Состояние последнего тика не совпало с записью".into());
        }
        Ok(true)
    }
    pub fn save(&mut self) -> Result<String, String> {
        self.save_in(std::path::Path::new("out/material-lab/recordings"))
    }
    fn save_in(&mut self, dir: &std::path::Path) -> Result<String, String> {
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
        seek_to_end: bool,
    ) -> Result<Self, String> {
        let file = PreparedFile::load(path, checksum, sha256)?;
        let tick = if seek_to_end { file.tape.end } else { file.tape.start };
        let mut replay = Self::default();
        replay.open_prepared(file)?;
        replay.seek(tick)?;
        Ok(replay)
    }
    fn open_prepared(&mut self, file: PreparedFile) -> Result<String, String> {
        if self.recording {
            return Err("Сначала остановите запись".into());
        }
        self.cache_enabled = file.tape.snapshot.len() <= CACHE_BYTES;
        self.tape = Some(file.tape);
        self.job = None;
        self.cache.clear();
        self.playing = false;
        self.position = None;
        self.target = None;
        let label = file.path.display().to_string();
        self.opened = Some(file.path);
        Ok(label)
    }
    /// Play the existing tape on a matching loaded world, using the normal
    /// before_tick/after_tick command and final-hash checks.
    pub(super) fn play_loaded(&mut self, path: &std::path::Path, sim: &BlastRange) -> Result<(), String> {
        self.open_file(path)?;
        let tape = self.tape.as_ref().ok_or("Нет записи")?;
        let initial = BlastRange::restore(tape.config, &tape.snapshot).ok_or("Не удалось восстановить снимок записи")?;
        if initial.state_hash() != sim.state_hash() || initial.tick != sim.tick {
            return Err("Загруженный мир не совпадает с началом записи".into());
        }
        self.position = Some(sim.tick);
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
            format!(
                "Перемотка: {} › {target} · {}…{}",
                self.job.as_ref().map_or(a, |j| j.sim.tick),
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
                top: px(3),
                bottom: px(3),
                width: percent(0),
                ..default()
            },
            BackgroundColor(theme::ACCENT),
        ));
    });
}
pub fn input(
    mut lab: ResMut<Laboratory>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    tracks: Query<(Entity, &Interaction, &bevy::ui::RelativeCursorPosition), With<Track>>,
    mut fills: Query<&mut Node, With<Fill>>,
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
    let width = if let Some((a, b)) = lab.replay.bounds() {
        if drag.is_none() && mouse.just_pressed(MouseButton::Left) {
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
    for mut node in &mut fills {
        if node.width != width {
            node.width = width;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        for _ in 0..100 {
            if let Some((s, _)) = replay.advance().unwrap() {
                return s;
            }
        }
        panic!("replay did not finish")
    }
    fn finish_with_effects(replay: &mut Replay) -> (BlastRange, fire::Effects) {
        for _ in 0..100 {
            if let Some(result) = replay.advance().unwrap() {
                return result;
            }
        }
        panic!("replay did not finish")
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
            tape: Some(decoded),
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
        for tick in 0..8 {
            if tick == 3 {
                assert!(original.execute_command(Command::Sculpt {
                    at: [105, 25, 102], edge: 1, material: 10, erase: false,
                }).accepted());
            }
            original.step();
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
        replay.open_prepared(PreparedFile::load(&path, Some(published), Some(digest)).unwrap()).unwrap();
        assert!(replay.play_loaded(&path, &original).is_err(), "a different tick/world must be rejected");
        let mut loaded = BlastRange::restore(original.config, &initial).unwrap();
        loaded.set_navigation_workers(2);
        loaded.set_physics_workers(2);
        replay.play_loaded(&path, &loaded).unwrap();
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
        assert!(replay.play_loaded(&path, &loaded).is_err(), "checksum is mandatory");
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
        let mut loaded = Replay {
            tape: Some(Tape::decode(&bytes).unwrap()),
            cache_enabled: true,
            ..Default::default()
        };
        loaded.seek(5).unwrap();
        let _ = finish(&mut loaded);
        assert!(loaded.cache.iter().any(|c| c.tick == 5));
        loaded.seek(7).unwrap();
        assert_eq!(loaded.job.as_ref().unwrap().sim.tick, 5);
        let _ = finish(&mut loaded);
        loaded.seek(8).unwrap();
        assert_eq!(loaded.job.as_ref().unwrap().sim.tick, 7);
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
        replay.seek(8).unwrap();
        let _ = replay.advance().unwrap();
        let progress = replay.job.as_ref().unwrap().sim.tick;
        replay.seek(10).unwrap();
        assert_eq!(replay.job.as_ref().unwrap().sim.tick, progress);
        let _ = finish(&mut replay);
        assert!(!replay.cache.is_empty());
        replay.start(&mut sim).unwrap();
        assert!(replay.cache.is_empty());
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
            tape: Some(Tape::decode(&bytes).unwrap()),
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
