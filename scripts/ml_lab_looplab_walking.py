#!/usr/bin/env python3
"""Export an offline LoopLab task for paired RL walking on seeded terrain."""

import argparse
import json
from pathlib import Path
import secrets
import sys

from ml_lab_looplab import EDITABLE_NAME, ROOT, SEED_EXCLUDE, digest, freeze_input, materialize_host, write_frozen
from ml_lab_walking_score import SUBJECT, SURFACES, trials
from walking_courses import START_CHECK, seeded_course_plan, start_route_plan
from walking_start_route import DEBRIS_KIND, METHODS as START_ROUTE_METHODS

SCORER = "ml_lab_walking_score.py"
SCORER_FILES = (
    SCORER, "ml_lab_host_score.py", "train_walking_rl.py", "walking_paired_recovery.py",
    "ml_lab_events.py", "rl_worker.py", "walking_courses.py", "walking_start_route.py",
)
FIT_SURFACE = "scripts/walking_paired_recovery.py"


def build_task(args):
    repo = ROOT.resolve()
    python = args.python.resolve(strict=True)
    if python.is_relative_to(repo):
        raise ValueError("The LoopLab Python runtime must be outside the editable checkout")
    if not 2 <= args.episodes <= 240 or args.episodes % 2 or not 1 <= args.workers <= 4:
        raise ValueError("Use 2–240 even training episodes and 1–4 workers")
    if not 0 <= args.train_seed < 2**64:
        raise ValueError("Training seed must be an unsigned 64-bit integer")
    method = getattr(args, "method", "paired")
    starting = method in START_ROUTE_METHODS
    fit_surface = "scripts/walking_start_route.py" if starting else FIT_SURFACE
    if starting:
        training, preview = start_route_plan(args.train_seed, args.episodes, SURFACES, debris=method == DEBRIS_KIND)
    else:
        training, preview = seeded_course_plan(args.train_seed, args.episodes, SURFACES)
    validation = trials(args.validation_seed, args.validation_pairs, method)
    holdout = trials(args.holdout_seed, args.holdout_pairs, method)
    banks = [{row[2] for row in split} for split in (training, preview, validation, holdout)]
    if sum(map(len, banks)) != len(set.union(*banks)):
        raise ValueError("Training, preview, validation and holdout must use disjoint geometry seeds")
    host = materialize_host(repo, args.host_dir, SCORER_FILES)
    worker = freeze_input(host, args.worker.resolve(strict=True))
    mounted = "walking-worker" + worker.suffix
    metric = {"kind": "stdout_json", "key": "metric"}
    limits = {"OPENBLAS_NUM_THREADS": "1", "OMP_NUM_THREADS": "1", "MKL_NUM_THREADS": "1"}
    config_dir = host / "evaluation-configs" / secrets.token_hex(16)

    def scorer(phase, seed, pairs):
        path = config_dir / f"{phase}.json"
        content = dict(worker=str(worker), worker_sha256=digest(worker), phase=phase, seed=seed,
                       pairs=pairs, workers=args.workers, method=method)
        write_frozen(path, json.dumps(content, sort_keys=True).encode("utf-8"))
        subject = "%subject%" if phase == "validation" else SUBJECT
        return dict(command=[str(python), "-I", str(host / SCORER), "--config", str(path), subject],
                    timeout=3600, env=limits, metric=metric)

    fit = [str(python), "-u", f"{EDITABLE_NAME}/scripts/train_walking_rl.py", "--looplab-fit",
           "--worker", mounted, "--run-dir", "ml-run", "--method", method, "--seeded-courses",
           "--seed", str(args.train_seed), "--episodes", str(args.episodes), "--threads", str(args.workers)]
    return dict(
        id=("rts_vox_start_route_debris" if method == DEBRIS_KIND else
            "rts_vox_start_route" if starting else "rts_vox_seeded_walking"), direction="max",
        goal=(("Улучшить выбор маршрута на старте у повреждённого паука RTS Vox. " if starting else
               "Улучшить ходьбу повреждённых шагоходов на разных трассах RTS Vox. ")
              +
              "Учебный прогон публикует в F9 текущие попытки, метрики, эфиры и записи. "
              "Закреплённый оценщик сравнивает финиши модели и обычных правил "
              "на одних и тех же новых картах и учитывает результат слабейшего семейства трасс."),
        editables=[dict(name=EDITABLE_NAME, path=str(repo), seed_mode="tracked", seed_exclude=list(SEED_EXCLUDE),
                        surface=[fit_surface],
                        protect=["crates/**", "data/**", *("scripts/" + name for name in SCORER_FILES
                                  if "scripts/" + name != fit_surface), "scripts/ml_lab_looplab.py",
                                 "scripts/ml_lab_looplab_walking.py"])],
        references=[dict(name=mounted, path=str(worker), mount=True)],
        cmd=dict(stages=[dict(name="fit", role="training", command=fit, timeout=7200,
                              env=limits, expect={"files": [SUBJECT, "ml-run/run.json", "ml-run/evaluation.csv"]})],
                 metric=dict(metric, subject_glob=[SUBJECT]), python=str(python),
                 host_scorer=scorer("validation", args.validation_seed, args.validation_pairs),
                 holdout_scorer=scorer("holdout", args.holdout_seed, args.holdout_pairs)),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("looplab-repo", "python", "worker", "host-dir", "output"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    for name in ("train-seed", "validation-seed", "holdout-seed"):
        parser.add_argument(f"--{name}", type=int, required=True)
    parser.add_argument("--episodes", type=int, default=24)
    parser.add_argument("--method", choices=("paired", *START_ROUTE_METHODS), default="paired")
    parser.add_argument("--validation-pairs", type=int, choices=range(1, len(START_CHECK) + 1), default=2)
    parser.add_argument("--holdout-pairs", type=int, choices=range(1, len(START_CHECK) + 1), default=4)
    parser.add_argument("--workers", type=int, choices=range(1, 5), default=2)
    args = parser.parse_args()
    if args.output.exists():
        parser.error("The task output already exists")
    sys.path.insert(0, str(args.looplab_repo.resolve(strict=True)))
    from looplab.adapters.tasks import validate_task

    task = build_task(args)
    validate_task(task)
    write_frozen(args.output, (json.dumps(task, indent=2, ensure_ascii=False) + "\n").encode("utf-8"))
    print(args.output.resolve())


if __name__ == "__main__":
    main()
