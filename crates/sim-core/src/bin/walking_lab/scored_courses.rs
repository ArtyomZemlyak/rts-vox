//! Portable game courses used for both fitness and replay.

use super::*;
use EngineSurface::*;
use RangeUnitKind::*;
use SuiteSplit::*;

struct Course {
    surface: EngineSurface,
    walker: RangeUnitKind,
    lost_leg: Option<usize>,
    split: Option<SuiteSplit>,
    label: &'static str,
    prepared: OnceLock<SurfaceWatch>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobility_fixture_is_outside_training_and_holdout() {
        let courses = ScoredCourses::new();
        assert_eq!(courses.indices("ALL").1, [0, 1, 2, 3, 4, 5]);
        assert_eq!(courses.indices("HOLDOUT").1, [6, 7, 9]);
        assert!(courses.fixtures[8].split.is_none());
        assert_eq!(courses.fixtures[8].walker, Walker04);
        assert_eq!(courses.fixtures[9].walker, Strider);
    }

    #[test]
    fn cold_batch_can_score_two_candidates_with_one_worker() {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        let rules = Arc::new(Tuning::disabled_zero());
        let mut courses = ScoredCourses::new();
        pool.install(|| {
            let candidates = [rules.clone(), rules.clone()];
            let scores = courses.evaluate("ALL", &candidates, None, false, false, &mut Vec::new());
            let expected = format!("{:.6}", courses.score("ALL", rules));
            assert_eq!(scores, [expected.clone(), expected]);
        });
    }
}

impl Course {
    fn new(
        surface: EngineSurface,
        walker: RangeUnitKind,
        lost_leg: Option<usize>,
        split: Option<SuiteSplit>,
        label: &'static str,
    ) -> Self {
        Self {
            surface,
            walker,
            lost_leg,
            split,
            label,
            prepared: OnceLock::new(),
        }
    }

    fn run(
        &self,
        tuning: Arc<Tuning>,
        capture: bool,
        live: Option<LiveAttempt>,
    ) -> io::Result<CourseRun> {
        self.prepare().run(tuning, capture, live, true)
    }

    fn prepare(&self) -> &SurfaceWatch {
        self.prepared
            .get_or_init(|| SurfaceWatch::with_walker(self.surface, self.walker, self.lost_leg))
    }

    fn score(&self, tuning: Arc<Tuning>) -> f64 {
        self.run(tuning, false, None)
            .expect("evaluate walking course")
            .score
    }
}

#[derive(Debug, PartialEq)]
struct CandidateScores {
    fitness: String,
    courses: Vec<f64>,
}

pub(super) struct ScoredCourses {
    fixtures: [Course; 10],
    next: [usize; 4],
}

impl ScoredCourses {
    pub(super) fn new() -> Self {
        Self {
            fixtures: [
                Course::new(
                    RockyBoulders,
                    Strider,
                    None,
                    Some(TrainIntact),
                    "Валуны · Страйдер",
                ),
                Course::new(SCanyonCauseway, Spider, None, Some(TrainIntact), "Овраг · Паук"),
                Course::new(
                    SplitStairRidge,
                    Walker04,
                    None,
                    Some(TrainIntact),
                    "Уступы · Ходок",
                ),
                Course::new(
                    TerracedHills,
                    Strider,
                    Some(0),
                    Some(TrainDamaged),
                    "Холмы · Страйдер без ноги",
                ),
                Course::new(
                    ConcreteSteelStairs,
                    Spider,
                    Some(1),
                    Some(TrainDamaged),
                    "Лестница · Паук без ноги",
                ),
                Course::new(
                    RockyBoulders,
                    Spider,
                    Some(2),
                    Some(TrainDamaged),
                    "Валуны · Паук без ноги",
                ),
                Course::new(
                    ForestedHills,
                    Commander,
                    None,
                    Some(HoldoutUnseen),
                    "Проверка · Лесные холмы",
                ),
                Course::new(
                    DebrisRubbleHeaps,
                    Spider,
                    Some(0),
                    Some(HoldoutUnseen),
                    "Проверка · Завалы",
                ),
                Course::new(
                    CrossSideSlope,
                    Walker04,
                    Some(1),
                    None,
                    "Косогор · Ходок без ноги",
                ),
                Course::new(
                    CrossSideSlope,
                    Strider,
                    Some(1),
                    Some(HoldoutUnseen),
                    "Проверка · Косогор · Страйдер без ноги",
                ),
            ],
            next: [0; 4],
        }
    }

    fn indices(&self, mode: &str) -> (usize, Vec<usize>) {
        let group = match mode {
            "INTACT" => (0, Some(TrainIntact)),
            "DAMAGED" => (1, Some(TrainDamaged)),
            "HOLDOUT" => (2, Some(HoldoutUnseen)),
            _ => (3, None),
        };
        let indices = self
            .fixtures
            .iter()
            .enumerate()
            .filter_map(|(i, course)| {
                group
                    .1
                    .map_or(matches!(course.split, Some(TrainIntact | TrainDamaged)), |split| course.split == Some(split))
                    .then_some(i)
            })
            .collect();
        (group.0, indices)
    }

    pub(super) fn score(&self, mode: &str, tuning: Arc<Tuning>) -> f64 {
        let (_, indices) = self.indices(mode);
        let scores = indices
            .par_iter()
            .map(|&i| self.fixtures[i].score(tuning.clone()))
            .collect::<Vec<_>>();
        scores.iter().sum::<f64>() / scores.len() as f64
    }

    pub(super) fn evaluate(
        &mut self,
        mode: &str,
        candidates: &[Arc<Tuning>],
        attempts: Option<&mut Attempts>,
        live: bool,
        course_metrics: bool,
        out: &mut impl Write,
    ) -> Vec<String> {
        let (group, indices) = self.indices(mode);
        let sampled = indices[self.next[group]];
        if attempts
            .as_ref()
            .is_some_and(|attempts| attempts.has_sample(candidates.len()))
        {
            self.next[group] = (self.next[group] + 1) % indices.len();
        }
        let fixtures = &self.fixtures;
        // World construction can schedule Rayon work. Prepare each course once
        // before candidates on the same pool can block on its initialization.
        if indices.iter().any(|&i| fixtures[i].prepared.get().is_none()) {
            indices.par_iter().for_each(|&i| {
                fixtures[i].prepare();
            });
        }
        let evaluate = |candidate: usize, recorded: Option<f64>| {
            let courses = indices
                .iter()
                .map(|&i| {
                    if i == sampled {
                        if let Some(score) = recorded {
                            return score;
                        }
                    }
                    fixtures[i].score(candidates[candidate].clone())
                })
                .collect::<Vec<_>>();
            let mean = courses.iter().sum::<f64>() / courses.len() as f64;
            CandidateScores { fitness: format!("{mean:.6}"), courses }
        };
        let scores = if let Some(attempts) = attempts {
            let course = &fixtures[sampled];
            if course_metrics {
                writeln!(out, "COURSE_TAPE\t{sampled}").unwrap();
            }
            attempts.record_scored_batch(
                candidates.len(),
                out,
                course.label,
                live,
                evaluate,
                |scores| &scores.fitness,
                |candidate, live| {
                    let run = course.run(candidates[candidate].clone(), true, live)?;
                    let tape = run.tape.expect("recorded walking score");
                    Ok((run.score, verify_tape(&tape)?))
                },
            )
        } else {
            (0..candidates.len())
                .into_par_iter()
                .map(|candidate| evaluate(candidate, None))
                .collect()
        };
        if course_metrics {
            for (column, &id) in indices.iter().enumerate() {
                let course = &fixtures[id];
                let holdout = u8::from(course.split == Some(HoldoutUnseen));
                write!(out, "COURSE\t{id}\t{holdout}\t{}", course.label).unwrap();
                for candidate in &scores {
                    write!(out, "\t{:.6}", candidate.courses[column]).unwrap();
                }
                writeln!(out).unwrap();
            }
        }
        scores.into_iter().map(|candidate| candidate.fitness).collect()
    }

    pub(super) fn benchmark(
        &self,
        ron_path: &str,
        csv_path: &str,
        replays: Option<&Path>,
        selection_start: Option<&Path>,
    ) -> io::Result<()> {
        let model =
            Arc::new(Tuning::from_ron(&fs::read_to_string(ron_path)?).map_err(io::Error::other)?);
        let baseline = Arc::new(Tuning::disabled_zero());
        let selection_start = selection_start.map(|path| {
            Tuning::from_ron(&fs::read_to_string(path)?).map(Arc::new).map_err(io::Error::other)
        }).transpose()?;
        if let Some(parent) = Path::new(csv_path)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        if let Some(directory) = replays {
            fs::create_dir_all(directory)?;
        }
        let mut csv = BufWriter::new(File::create(csv_path)?);
        write!(csv, "scenario,split,base_score,ml_score,delta_score,base_arrived,ml_arrived,base_ticks,ml_ticks,base_progress,ml_progress,base_stalls,ml_stalls")?;
        if selection_start.is_some() {
            write!(csv, ",start_score,start_arrived,start_ticks")?;
        }
        writeln!(csv)?;
        for (index, course) in self.fixtures.iter().enumerate() {
            let split = match course.split {
                Some(TrainIntact) => "train_intact",
                Some(TrainDamaged) => "train_damaged",
                Some(HoldoutUnseen) => "HOLDOUT_UNSEEN",
                None => "MOBILITY_CHECK",
            };
            let base = course.run(baseline.clone(), replays.is_some(), None)?;
            let trained = course.run(model.clone(), replays.is_some(), None)?;
            let start_model = selection_start.as_ref().filter(|_| course.split.is_some());
            let different_start = start_model.filter(|start| *start != &model)
                .map(|start| course.run(start.clone(), replays.is_some(), None))
                .transpose()?;
            let start = start_model.map(|_| different_start.as_ref().unwrap_or(&trained));
            if let Some(directory) = replays {
                for (role, run) in [("rules", &base), ("candidate", &trained)]
                    .into_iter().chain(start.map(|run| ("start", run)))
                {
                    let tape = run.tape.as_ref().expect("recorded course benchmark");
                    let path = directory.join(format!("{index}-{role}.rtsr"));
                    let staging = path.with_added_extension(format!("partial.{}", std::process::id()));
                    write_atomic(&path, &staging, &tape.encode(), true)?;
                }
            }
            write!(
                csv,
                "{},{},{:.6},{:.6},{:.6},{},{},{},{},{:.3},{:.3},{},{}",
                course.label,
                split,
                base.score,
                trained.score,
                trained.score - base.score,
                base.arrived,
                trained.arrived,
                base.elapsed,
                trained.elapsed,
                base.progress,
                trained.progress,
                base.stalls,
                trained.stalls,
            )?;
            if let Some(start) = start {
                write!(csv, ",{:.6},{},{}", start.score, start.arrived, start.elapsed)?;
            } else if selection_start.is_some() {
                write!(csv, ",,,")?;
            }
            writeln!(csv)?;
        }
        csv.flush()
    }
}
