#!/usr/bin/env python3
"""Export an offline LoopLab task for adaptive forecast budgets in RTS Vox."""

import argparse
import json
from pathlib import Path
import secrets
import sys

from battle_tactics_policy import ARENA_TITLES
from ml_lab_breadth_score import SUBJECT
from ml_lab_looplab import EDITABLE_NAME, ROOT, SEED_EXCLUDE, digest, freeze_input, materialize_host, write_frozen

SCORER = "ml_lab_breadth_score.py"
SCORER_FILES = (
    SCORER, "train_contact_breadth.py", "watch_contact_gain.py", "ml_lab_host_score.py", "ml_lab_events.py",
    "battle_tactics_policy.py", "train_battle_meta_rl.py", "train_battle_ai_ml.py", "score_battle_ai_ml.py",
)


def build_task(args):
    repo = ROOT.resolve()
    python = args.python.resolve(strict=True)
    if python.is_relative_to(repo):
        raise ValueError("The LoopLab Python runtime must be outside the editable checkout")
    banks = [*args.train_seed, args.preview_seed, *args.validation_seed, *args.holdout_seed]
    if len(args.train_seed) < 2 or len(set(banks)) != len(banks) or not all(0 <= seed < 2**64 for seed in banks):
        raise ValueError("Use disjoint unsigned training, preview, validation and holdout seeds")
    host = materialize_host(repo, args.host_dir, SCORER_FILES)
    fixed = {name: freeze_input(host, getattr(args, name).resolve(strict=True)) for name in ("worker", "pack", "gain")}
    mounted = dict(worker="battle-worker" + fixed["worker"].suffix, pack="battle-pack.ron", gain="forecast-gain.txt")
    references = [{"name": mounted[name], "path": str(path), "mount": True} for name, path in fixed.items()]
    setup = {key: value for name, path in fixed.items()
             for key, value in ((name, str(path)), (f"{name}_sha256", digest(path)))}
    families = list(dict.fromkeys(args.family or ("tanks10", "ridge", "crossing")))
    setup.update(families=families, workers=args.workers)
    metric = {"kind": "stdout_json", "key": "metric"}
    limits = {"OPENBLAS_NUM_THREADS": "1", "OMP_NUM_THREADS": "1", "MKL_NUM_THREADS": "1"}
    config_dir = host / "evaluation-configs" / secrets.token_hex(16)

    def scorer(phase, seeds):
        path = config_dir / f"{phase}.json"
        contents = json.dumps(dict(setup, phase=phase, seeds=seeds), sort_keys=True).encode("utf-8")
        write_frozen(path, contents)
        subject = "%subject%" if phase == "validation" else SUBJECT
        return dict(command=[str(python), "-I", str(host / SCORER), "--config", str(path), subject],
                    timeout=3600, env=limits, metric=metric)

    fit = [str(python), "-u", f"{EDITABLE_NAME}/scripts/train_contact_breadth.py",
           "--worker", mounted["worker"], "--pack", mounted["pack"], "--gain", mounted["gain"],
           "--run-dir", "ml-run", "--looplab-fit", "--holdout-seed", str(args.preview_seed),
           "--workers", str(args.workers)]
    for flag, values in (("--train-seed", args.train_seed), ("--family", families)):
        for value in values:
            fit.extend((flag, str(value)))
    return dict(
        id="rts_vox_forecast_breadth", direction="max",
        goal=("Улучшить выбор между двумя и четырьмя прогнозами в боях RTS Vox. "
              "Учебная проверка публикует эфир и записи в F9. Закреплённый оценщик сравнивает модель "
              "с правилом по уверенности на отдельных аренах, за обе стороны и на обоих стартах. "
              "Итог учитывает очки и тики прогноза в самом слабом семействе."),
        editables=[dict(name=EDITABLE_NAME, path=str(repo), seed_mode="tracked", seed_exclude=list(SEED_EXCLUDE),
                        surface=["scripts/train_contact_breadth.py"],
                        protect=["crates/**", "data/**", *("scripts/" + name for name in SCORER_FILES
                                  if name != "train_contact_breadth.py"), "scripts/ml_lab_looplab.py",
                                 "scripts/ml_lab_looplab_breadth.py"])],
        references=references,
        cmd=dict(stages=[dict(name="fit", role="training", command=fit, timeout=7200,
                              env=limits, expect={"files": [SUBJECT, "ml-run/run.json", "ml-run/verification.json"]})],
                 metric=dict(metric, subject_glob=[SUBJECT]), python=str(python),
                 host_scorer=scorer("validation", args.validation_seed),
                 holdout_scorer=scorer("holdout", args.holdout_seed)),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("looplab-repo", "python", "worker", "pack", "gain", "host-dir", "output"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    for name in ("train-seed", "validation-seed", "holdout-seed"):
        parser.add_argument(f"--{name}", type=int, action="append", required=True)
    parser.add_argument("--preview-seed", type=int, required=True)
    parser.add_argument("--family", choices=ARENA_TITLES, action="append")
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
