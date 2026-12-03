use super::{config, BlastRange, MetaOrderCounts};
use std::collections::BTreeMap;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

pub(super) enum Mode<'a> {
    Save(&'a str),
    Resume(&'a str),
}

#[derive(Clone, Copy)]
pub(super) struct SavedTrial {
    arena_index: usize,
    trial_index: usize,
    tick: u32,
    accepted: [MetaOrderCounts; 2],
    checksum: u64,
}

pub(super) struct Store {
    path: PathBuf,
    identity: String,
    saving: bool,
    trials: BTreeMap<String, SavedTrial>,
}

impl Store {
    pub(super) fn open(mode: Mode<'_>, args: &[String]) -> Self {
        let identity = identity(args);
        let (path, saving) = match mode {
            Mode::Save(path) => (PathBuf::from(path), true),
            Mode::Resume(path) => (PathBuf::from(path), false),
        };
        let mut trials = BTreeMap::new();
        if saving {
            fs::create_dir(&path).expect("create new opening checkpoint directory");
        } else {
            let manifest = fs::read_to_string(path.join("manifest.tsv"))
                .expect("read opening checkpoint manifest");
            let mut lines = manifest.lines();
            assert_eq!(
                lines.next(),
                Some(identity.as_str()),
                "opening checkpoint configuration changed"
            );
            for line in lines {
                let (name, data) = line.split_once('\t').expect("opening checkpoint row");
                let fields: [u64; 8] = data
                    .split('\t')
                    .map(|s| s.parse().expect("opening checkpoint number"))
                    .collect::<Vec<_>>()
                    .try_into()
                    .expect("opening checkpoint column count");
                let [arena_index, trial_index, tick, moves, attacks, other_moves, other_attacks, checksum] =
                    fields;
                let trial = SavedTrial {
                    arena_index: arena_index.try_into().unwrap(),
                    trial_index: trial_index.try_into().unwrap(),
                    tick: tick.try_into().unwrap(),
                    accepted: [
                        MetaOrderCounts {
                            moves: moves.try_into().unwrap(),
                            attacks: attacks.try_into().unwrap(),
                        },
                        MetaOrderCounts {
                            moves: other_moves.try_into().unwrap(),
                            attacks: other_attacks.try_into().unwrap(),
                        },
                    ],
                    checksum,
                };
                assert!(
                    trials.insert(name.to_owned(), trial).is_none(),
                    "duplicate opening checkpoint"
                );
            }
        }
        Self {
            path,
            identity,
            saving,
            trials,
        }
    }

    pub(super) fn save(
        &self,
        arena_index: usize,
        trial_index: usize,
        world: &BlastRange,
        accepted: [MetaOrderCounts; 2],
    ) -> Option<SavedTrial> {
        if !self.saving {
            return None;
        }
        // The settled support cache is rebuilt on restore. A match with
        // resting debris has diverged after restoring identical bytes.
        // Keep those trials on the uninterrupted path.
        let debris = &world.matter.debris;
        if debris.fragments.iter().chain(debris.corpses.values()).any(|piece| piece.resting) {
            return None;
        }
        let bytes = world.snapshot();
        let trial = SavedTrial {
            arena_index,
            trial_index,
            tick: world.tick,
            accepted,
            checksum: checksum(&bytes),
        };
        fs::write(trial.file(&self.path), bytes).expect("save opening checkpoint");
        Some(trial)
    }

    pub(super) fn restore(
        &self,
        arena: &str,
        allied: bool,
        action: usize,
    ) -> Option<(BlastRange, [MetaOrderCounts; 2])> {
        let trial = self.trials.get(&name(arena, allied, action))?;
        let bytes = fs::read(trial.file(&self.path)).expect("read opening checkpoint");
        assert_eq!(
            checksum(&bytes),
            trial.checksum,
            "opening checkpoint checksum"
        );
        let mut world = BlastRange::restore(config(), &bytes).expect("restore opening checkpoint");
        assert_eq!(world.tick, trial.tick, "opening checkpoint tick");
        world.set_physics_workers(1);
        Some((world, trial.accepted))
    }

    pub(super) fn finish(&self, aliases: &str) {
        if self.saving {
            let mut manifest = self.identity.clone();
            manifest.push('\n');
            manifest.push_str(aliases);
            let pending = self.path.join("manifest.tmp");
            fs::write(&pending, manifest).expect("write opening checkpoint manifest");
            fs::rename(pending, self.path.join("manifest.tsv"))
                .expect("publish opening checkpoint manifest");
        }
    }
}

impl SavedTrial {
    fn file(&self, root: &Path) -> PathBuf {
        root.join(format!(
            "{}-{}.snapshot",
            self.arena_index, self.trial_index
        ))
    }

    pub(super) fn alias(self, arena: &str, allied: bool, action: usize) -> String {
        let [a, b] = self.accepted;
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            name(arena, allied, action),
            self.arena_index,
            self.trial_index,
            self.tick,
            a.moves,
            a.attacks,
            b.moves,
            b.attacks,
            self.checksum
        )
    }
}

fn name(arena: &str, allied: bool, action: usize) -> String {
    format!("{arena}:{}:{action}", u8::from(allied))
}

fn checksum(bytes: &[u8]) -> u64 {
    let mut hash = DefaultHasher::new();
    bytes.hash(&mut hash);
    hash.finish()
}

fn identity(args: &[String]) -> String {
    let mut hash = DefaultHasher::new();
    let executable = std::env::current_exe().expect("locate opening checkpoint worker");
    fs::read(executable)
        .expect("read opening checkpoint worker")
        .hash(&mut hash);
    for (index, arg) in args.iter().enumerate().skip(2) {
        if matches!(index, 4 | 5)
            || [
                "--meta-order-checkpoints=",
                "--meta-order-preview",
                "--meta-order-plan=",
                "--meta-order-plan-partial",
                "--meta-order-save=",
                "--meta-order-resume=",
                "--meta-order-end-hash",
            ]
            .iter()
            .any(|prefix| arg.starts_with(prefix))
        {
            continue;
        }
        arg.hash(&mut hash);
        if ((index == 2 || index == 3) && arg != "rules") || (index >= 9 && !arg.starts_with("--"))
        {
            fs::read(arg)
                .expect("read opening checkpoint policy")
                .hash(&mut hash);
        }
    }
    format!("meta-opening-checkpoint-v1\t{:016x}", hash.finish())
}
