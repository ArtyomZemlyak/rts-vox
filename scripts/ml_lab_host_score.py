#!/usr/bin/env python3
"""Measure an existing RTS model with a fixed worker; never train or import candidate code."""

from __future__ import annotations

import argparse
import csv
from contextlib import nullcontext
import hashlib
import importlib.util
import json
import math
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def training_python() -> str:
    configured = os.environ.get("RTS_ML_PYTHON")
    if configured:
        return configured
    rel = "Scripts/python.exe" if os.name == "nt" else "bin/python"
    here = Path(__file__).resolve()
    for base in (here.parent.parent, here.parent.parent.parent):
        local = base / ".venv-ml" / rel
        if local.is_file():
            return str(local)
    return sys.executable


def read_rows(path: Path) -> list[dict[str, str]]:
    with path.open(encoding="utf-8", newline="") as stream:
        return list(csv.DictReader(stream))


def finite_mean(rows: list[dict[str, str]], key: str) -> float:
    if not rows:
        raise ValueError("Проверка не содержит ни одного HOLDOUT-сценария")
    values = [float(row[key]) for row in rows]
    if not all(math.isfinite(value) for value in values):
        raise ValueError(f"Неконечное значение {key} в отчёте")
    return sum(values) / len(values)


def run_checked(
    command: list[str], cwd: Path, env: dict[str, str] | None = None
) -> subprocess.CompletedProcess:
    result = subprocess.run(
        command,
        cwd=cwd,
        env=env,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    if result.returncode != 0:
        raise RuntimeError(
            f"Проверка завершилась с кодом {result.returncode}: "
            f"{(result.stderr or result.stdout)[-2000:]}"
        )
    return result


def publish_replays(
    workspace: Path, staging: Path, report: Path, producer: dict, arena_seed: int | None
) -> bool:
    rows = read_rows(report)
    holdout = next((row for row in rows if row["split"].startswith("HOLDOUT")), None)
    if holdout is None or not all((staging / f"{side}.rtsr").is_file() for side in ("Allied", "Enemy")):
        return False
    arena = holdout["arena"]
    output_dir = workspace / "replays"
    output_dir.mkdir(exist_ok=True)
    if output_dir.resolve() != output_dir:
        raise OSError("Replay directory is outside the evaluation workspace")
    artifacts = []
    for side in ("Allied", "Enemy"):
        row = next(row for row in rows if row["arena"] == arena and row["side"] == side)
        recording = staging / f"{side}.rtsr"
        sha256 = digest(recording)
        artifact = Path("replays") / f"{sha256}.rtsr"
        target = workspace / artifact
        if target.is_symlink():
            raise OSError("Replay output path is a symlink")
        if target.is_file() and digest(target) == sha256:
            recording.unlink()
        else:
            recording.replace(target)
        artifacts.append({
            "path": artifact.as_posix(),
            "kind": "replay",
            "format": "rts-vox/rtslab01",
            "label": f"{arena} · {side}",
            "sha256": sha256,
            "scope": {"arena": arena, "side": side, "opponent": "Rules", "seed": arena_seed,
                      "split": row["split"]},
            "metrics": {"score": float(row["score"]), "win": int(row["win"])},
        })
    manifest = staging / "looplab-artifacts.json"
    manifest.write_text(json.dumps({"schema": 1, "producer": producer, "artifacts": artifacts},
                                   ensure_ascii=False, allow_nan=False, indent=2) + "\n", encoding="utf-8")
    manifest.replace(workspace / manifest.name)
    return True


def score(args) -> dict:
    model = args.model.resolve()
    worker = args.worker.resolve()
    if not model.is_file() or model.stat().st_size == 0 or not worker.is_file():
        raise ValueError("Нужны существующие непустые model.ron и worker")
    report = args.report.resolve() if args.report else model.parent / "looplab-validation.csv"
    command = [str(worker), "--benchmark", str(model)]
    if args.trainer == "walking":
        command.extend(["--csv", str(report), "--threads", str(args.threads)])
    elif args.trainer == "navigation":
        if not args.base_ron:
            raise ValueError("Для navigation нужен --base-ron")
        command = [
            str(worker),
            "--benchmark",
            str(args.base_ron.resolve()),
            str(model),
            str(report),
        ]
    elif args.trainer == "battle" and args.arena_seed is None:
        command.append(str(report))
    elif args.trainer == "battle":
        scorer = Path(__file__).resolve().with_name("score_battle_ai_ml.py")
        command = [
            training_python(),
            str(scorer),
            str(worker),
            str(model),
            "--report",
            str(report),
            "--expected-arenas",
            str(5 * args.variants),
            "--arena-seed",
            str(args.arena_seed),
            "--variants-per-family",
            str(args.variants),
            "--threads",
            str(args.threads),
        ]
    else:
        raise ValueError(f"Неизвестный тренер: {args.trainer}")
    env = {
        **os.environ,
        "RTS_ML_THREADS": str(args.threads),
        "RAYON_NUM_THREADS": str(args.threads),
    }
    workspace = Path.cwd()
    capture = args.trainer == "battle" and args.publish_replays
    if capture:
        try:
            (workspace / "looplab-artifacts.json").unlink(missing_ok=True)
        except OSError as error:
            print(f"Запись боёв недоступна: {error}", file=sys.stderr)
            capture = False
    with TemporaryDirectory(prefix="rts-replays-", dir=workspace) if capture else nullcontext() as staging:
        if staging:
            env["RTS_ML_REPLAY_DIR"] = str(Path(staging).resolve())
        return measure(args, command, env, workspace, model, worker, report, staging)


def measure(args, command, env, workspace, model, worker, report, staging) -> dict:
    completed = run_checked(command, workspace, env=env)
    measured = {}
    extra = {}
    if args.trainer == "battle" and args.arena_seed is not None:
        lines = [line for line in completed.stdout.splitlines() if line.strip()]
        measured = json.loads(lines[-1]) if lines else {}
        metric = measured.get("family_floor_score")
        metric_name = "battle_family_floor"
    elif args.trainer == "battle":
        scorer_path = Path(__file__).resolve().with_name("score_battle_ai_ml.py")
        spec = importlib.util.spec_from_file_location("_host_score_battle_ai_ml", scorer_path)
        if spec is None or spec.loader is None:
            raise RuntimeError(f"Не удалось загрузить модуль {scorer_path}")
        battle_scorer = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(battle_scorer)

        rows = [row for row in read_rows(report) if row["split"] in {"HOLDOUT", "HOLDOUT_UNSEEN"}]
        measured = battle_scorer.summarize(rows)
        metric = measured["robust_score"]
        metric_name = "battle_holdout_robust"
    else:
        rows = [row for row in read_rows(report) if row["split"] in {"HOLDOUT", "HOLDOUT_UNSEEN"}]
        key = "ml_score" if args.trainer == "walking" else "v5_score"
        metric = finite_mean(rows, key)
        metric_name = f"{args.trainer}_holdout_score"
        if args.trainer == "navigation":
            extra["gate_passed"] = float("PROMOTION_GATE: PASS" in completed.stdout)
    if not isinstance(metric, (int, float)) or not math.isfinite(metric):
        raise ValueError("Scorer не вернул конечную метрику")
    result = {
        "metric": float(metric),
        "metric_name": metric_name,
        "measured": True,
        "trainer": args.trainer,
        "model_sha256": digest(model),
        "worker_sha256": digest(worker),
        "validation_seed": args.arena_seed,
        "report": str(report),
        **measured,
        **extra,
    }

    if staging:
        producer = {"worker_sha256": result["worker_sha256"], "model_sha256": result["model_sha256"]}
        try:
            if publish_replays(workspace, Path(staging), report, producer, args.arena_seed):
                result["artifact_manifest"] = "looplab-artifacts.json"
        except OSError as error:
            print(f"Записи боёв не опубликованы: {error}", file=sys.stderr)
    return result


def parser() -> argparse.ArgumentParser:
    result = argparse.ArgumentParser(description=__doc__)
    result.add_argument("model", type=Path)
    result.add_argument("--trainer", choices=("walking", "navigation", "battle"), required=True)
    result.add_argument("--worker", type=Path, required=True)
    result.add_argument("--report", type=Path)
    result.add_argument("--publish-replays", action="store_true", help="Publish evaluated battle tapes in the current node directory")
    result.add_argument("--base-ron", type=Path)
    result.add_argument("--arena-seed", type=int)
    result.add_argument("--variants", type=int, choices=range(1, 9), default=1)
    result.add_argument("--threads", type=int, choices=range(1, 5), default=2)
    return result


def main() -> int:
    try:
        result = score(parser().parse_args())
        print(json.dumps(result, ensure_ascii=False, allow_nan=False))
        return 0
    except (OSError, RuntimeError, ValueError, KeyError, IndexError) as error:
        print(json.dumps({"status": "failed", "error": str(error)}, ensure_ascii=False), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
