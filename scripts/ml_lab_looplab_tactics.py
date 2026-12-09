#!/usr/bin/env python3
"""Export an offline LoopLab search task for a mid-battle tactical policy."""

import argparse
import json
from pathlib import Path
import random
import secrets
import sys

import battle_tactics_warmup as warmup
from ml_lab_looplab import EDITABLE_NAME, ROOT, SEED_EXCLUDE, digest, freeze_input, materialize_host, write_frozen
from train_battle_meta_rl import tactic_titles

SCORE = "ml_lab_tactics_score.py"
POLICY = "ml-run/policy.json"
SCORER_FILES = (SCORE, "battle_tactics_policy.py", "rl_worker.py", "ml_lab_host_score.py")
LAYOUTS_PER_SEED = 12  # Six families, with close and approach deployments.


def sampled_seeds(seed, count, occupied):
    rng = random.Random(seed)
    chosen = []
    seen = set()
    while len(chosen) < count:
        candidate = (1 << 62) | rng.getrandbits(62)
        if candidate not in seen and all(not start <= candidate < end for start, end in occupied):
            chosen.append(candidate)
            seen.add(candidate)
    return chosen


def build_task(args):
    repo = ROOT.resolve()
    python = args.python.resolve(strict=True)
    if python.is_relative_to(repo):
        raise ValueError("The LoopLab Python runtime must be outside the editable checkout")
    host = materialize_host(repo, args.host_dir, SCORER_FILES)
    worker = freeze_input(host, args.worker.resolve(strict=True))
    packs = [freeze_input(host, pack.resolve(strict=True)) for pack in args.packs]
    pack_names = [f"tactic-pack-{index:02}.ron" for index in range(1, len(packs) + 1)]
    worker_name = "battle-worker" + worker.suffix
    references = [{"name": worker_name, "path": str(worker), "mount": True}, *(
        {"name": name, "path": str(pack), "mount": True}
        for name, pack in zip(pack_names, packs, strict=True)
    )]
    metric = {"kind": "stdout_json", "key": "metric"}
    fixed = dict(worker=str(worker), worker_sha256=digest(worker), packs=[str(pack) for pack in packs],
                 packs_sha256=[digest(pack) for pack in packs], decision_ticks=args.decision_ticks,
                 training_seed=args.seed, training_fights=args.rounds * args.battles_per_round,
                 workers=args.workers)
    titles = tactic_titles([{"path": path, "sha256": checksum}
                            for path, checksum in zip(args.packs, fixed["packs_sha256"], strict=True)])

    def scorer(seed, cases, key):
        setup = dict(fixed, verify_seed=seed, cases=cases, publish_replays=key == "validation",
                     tactic_titles=titles, score_by=args.score_by)
        subject = "%subject%"
        if key == "holdout":
            # Master resolves %subject% during validation only. The finish scorer reads the
            # node workdir directly, using the same fixed artifact declared by the training stage.
            subject = POLICY
            setup["fixed_subject"] = POLICY
        if key == "holdout" and args.score_by == "worst-family":
            occupied = (
                (args.seed, args.seed + (fixed["training_fights"] + LAYOUTS_PER_SEED - 1) // LAYOUTS_PER_SEED),
                (args.validation_seed, args.validation_seed + args.validation_cases // LAYOUTS_PER_SEED),
            )
            setup["sampled_seeds"] = sampled_seeds(seed, cases // LAYOUTS_PER_SEED, occupied)
        config = json.dumps(setup, sort_keys=True).encode("utf-8")
        # A filename independent of the seed value keeps the holdout seed out of the task.
        path = host / "evaluation-configs" / secrets.token_hex(16) / f"{key}.json"
        write_frozen(path, config)
        return {
            "command": [str(python), "-I", str(host / SCORE), "--config", str(path), subject],
            "timeout": 3600,
            "env": {"OPENBLAS_NUM_THREADS": "1", "OMP_NUM_THREADS": "1", "MKL_NUM_THREADS": "1",
                    "PYTHONIOENCODING": "utf-8"},
            "metric": metric,
        }

    train = [
        str(python), "-E", "-u", f"{EDITABLE_NAME}/scripts/train_battle_tactics_rl.py",
        "--worker", worker_name, "--run-dir", "ml-run", "--train-only", "--looplab-fit",
        "--seed", str(args.seed),
        "--rounds", str(args.rounds), "--battles-per-round", str(args.battles_per_round),
        "--decision-ticks", str(args.decision_ticks), "--workers", str(args.workers), "--device", args.device,
    ]
    reports = [POLICY, "ml-run/run.json"]
    if args.paired_warmup_cases:
        train.extend(("--paired-warmup-cases", str(args.paired_warmup_cases)))
        reports.extend(("ml-run/paired-warmup.json", "ml-run/policy-warmup.pt"))
    if args.paired_warmup_data:
        dataset = freeze_input(host, args.paired_warmup_data.resolve(strict=True))
        metadata = warmup.read_metadata(dataset)
        settings = metadata.get("settings", {})
        cases = metadata.get("cases")
        key_fields = ("worker_sha256", "packs_sha256", "decision_ticks")
        if (metadata.get("seed") != args.seed or metadata.get("windows") != list(warmup.PROBE_WINDOWS)
                or not isinstance(cases, list) or len(cases) != args.paired_warmup_cases
                or any(settings.get(key) != fixed[key] for key in key_fields)):
            raise ValueError("Prepared warm-up data disagrees with the task seed, cases, tactics or worker")
        name = "paired-warmup.npz"
        references.append({"name": name, "path": str(dataset), "mount": True})
        train.extend(("--paired-warmup-data", name))
    train.extend(pack_names)
    goal = ("Улучшить выбор тактики по ходу боёв RTS Vox. "
            "Тренируйте на заданном наборе арен. Победа даёт очко, ничья половину. "
            "Сравнение с обычными правилами проходит на обоих стартах и с обеих сторон.")
    if args.score_by == "worst-family":
        goal += " При отборе учитывается прирост в самом слабом семействе арен."
    else:
        goal += " При отборе учитывается средний прирост матчевых очков."
    return {
        "id": "rts_vox_tactical_policy",
        "goal": goal,
        "direction": "max",
        "editables": [{
            "name": EDITABLE_NAME, "path": str(repo), "seed_mode": "tracked",
            "seed_exclude": list(SEED_EXCLUDE), "surface": ["scripts/train_battle_tactics_rl.py"],
            "protect": ["crates/**", "data/**", "scripts/ml_lab_tactics_score.py",
                        "scripts/battle_tactics_policy.py", "scripts/battle_opening_env.py", "scripts/rl_worker.py",
                        "scripts/battle_tactics_warmup.py"],
        }],
        "references": references,
        "cmd": {
            "stages": [{"name": "fit", "role": "training", "command": train, "timeout": 7200,
                        "expect": {"files": reports}}],
            "metric": {**metric, "subject_glob": [POLICY]},
            "host_scorer": scorer(args.validation_seed, args.validation_cases, "validation"),
            "holdout_scorer": scorer(args.holdout_seed, args.holdout_cases, "holdout"),
            "python": str(python),
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--looplab-repo", type=Path, required=True)
    parser.add_argument("--python", type=Path, required=True)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--host-dir", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--seed", type=int, default=20261206)
    parser.add_argument("--validation-seed", type=int, required=True)
    parser.add_argument("--holdout-seed", type=int)
    parser.add_argument("--validation-cases", type=int, default=12)
    parser.add_argument("--holdout-cases", type=int, default=60)
    parser.add_argument("--score-by", choices=("mean", "worst-family"), default="mean",
                        help="Rank candidates by average gain or by the weakest arena family")
    parser.add_argument("--rounds", type=int, default=8)
    parser.add_argument("--battles-per-round", type=int, default=12)
    parser.add_argument("--paired-warmup-cases", type=int, default=0,
                        help="Measure alternate tactics on this many of the training layouts before PPO")
    parser.add_argument("--paired-warmup-data", type=Path, help="Mount a checked, prepared warm-up dataset")
    parser.add_argument("--decision-ticks", type=int, default=80)
    parser.add_argument("--workers", type=int, choices=range(1, 5), default=2)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
    parser.add_argument("packs", type=Path, nargs="+")
    args = parser.parse_args()
    if min(args.validation_cases, args.holdout_cases, args.rounds, args.battles_per_round, args.decision_ticks) < 1:
        parser.error("Counts and the decision interval must be positive")
    if args.decision_ticks >= 2**32:
        parser.error("The decision interval must fit in the worker's uint32 field")
    if not 0 <= args.paired_warmup_cases <= args.rounds * args.battles_per_round:
        parser.error("Paired warm-up must fit within the training layouts")
    if args.paired_warmup_data and not args.paired_warmup_cases:
        parser.error("--paired-warmup-data requires --paired-warmup-cases")
    if args.score_by == "worst-family" and (args.validation_cases % LAYOUTS_PER_SEED
                                            or args.holdout_cases % LAYOUTS_PER_SEED):
        parser.error("Worst-family scoring needs complete 12-layout banks in validation and holdout")
    if len(args.packs) >= 32:
        parser.error("The worker accepts at most 31 ML packs")
    if args.holdout_seed is None:
        args.holdout_seed = (1 << 62) | secrets.randbits(62)
    if not 0 <= args.holdout_seed < 2**63:
        parser.error("The holdout seed must fit in the supported positive 63-bit range")
    banks = [(args.seed, args.rounds * args.battles_per_round), (args.validation_seed, args.validation_cases)]
    if args.score_by == "mean":
        banks.append((args.holdout_seed, args.holdout_cases))
    ranges = sorted((seed, seed + (cases + LAYOUTS_PER_SEED - 1) // LAYOUTS_PER_SEED)
                    for seed, cases in banks)
    if any(start < 0 or end > 2**63 for start, end in ranges):
        parser.error("The seed ranges must fit in the supported positive 63-bit range")
    if any(end > start for (_, end), (start, _) in zip(ranges, ranges[1:])):
        parser.error("Training, validation and holdout seeds must not overlap")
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
