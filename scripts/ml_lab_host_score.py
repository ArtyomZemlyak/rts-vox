#!/usr/bin/env python3
"""Measure an existing RTS model with a fixed worker; never train or import candidate code."""

from __future__ import annotations

import argparse
import csv
from contextlib import nullcontext, suppress
import hashlib
import importlib.util
import json
import math
import os
from pathlib import Path
import subprocess
import sys
from tempfile import NamedTemporaryFile, TemporaryDirectory
from threading import Lock
import uuid


def digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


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
) -> tuple[str, str] | None:
    rows = read_rows(report)
    holdout = next((row for row in rows if row["split"].startswith("HOLDOUT")), None)
    if holdout is None:
        return None
    arena = holdout["arena"]
    entries = []
    for side in ("Allied", "Enemy"):
        matches = [row for row in rows if row["arena"] == arena and row["side"] == side]
        recording = staging / f"{side}.rtsr"
        if len(matches) != 1:
            return None
        row = matches[0]
        try:
            score, win = float(row["score"]), int(row["win"])
        except (KeyError, ValueError):
            return None
        if not math.isfinite(score) or win not in (-1, 0, 1):
            return None
        entries.append((recording, {
            "label": f"{arena} · {side}",
            "scope": {"arena": arena, "side": side, "opponent": "Rules", "seed": arena_seed,
                      "split": row["split"]},
            "metrics": {"score": score, "win": win},
        }))
    return publish_replay_artifacts(workspace, staging, entries, producer)


def validation_progress(workspace, total):
    """Publish counts for the active LoopLab validation, without touching its metrics."""
    try:
        receipt = workspace / ".looplab-metrics-attempt.json"
        with receipt.open("rb") as stream:
            identity = json.loads(stream.read(4096))
        attempt = identity["attempt"]
        if type(attempt) is not int or attempt < 0:
            return None
    except (OSError, ValueError, KeyError, TypeError):
        return None

    done = 0
    guard = Lock()

    def publish(completed):
        nonlocal done
        with guard:
            done += completed
            pending = None
            try:
                with NamedTemporaryFile(mode="w", encoding="utf-8", dir=workspace,
                                        prefix=".score-progress-", delete=False) as stream:
                    pending = Path(stream.name)
                    json.dump(dict(attempt=attempt, done=done, total=total), stream)
                    stream.write("\n")
                pending.replace(workspace / "looplab-score-progress.json")
            except OSError as error:
                print(f"Could not publish evaluation progress: {error}", file=sys.stderr, flush=True)
            finally:
                if pending is not None:
                    with suppress(OSError):
                        pending.unlink(missing_ok=True)

    publish(0)
    return publish


def publish_replay_artifacts(
    workspace: Path, staging: Path, entries: list[tuple[Path, dict]], producer: dict,
) -> tuple[str, str] | None:
    if not entries:
        return None
    prepared = []
    for recording, metadata in entries:
        if not recording.is_file() or recording.stat().st_size < 36:
            return None
        with recording.open("rb") as stream:
            if stream.read(8) != b"RTSLAB01":
                return None
            stream.seek(-8, os.SEEK_END)
            wire_checksum = int.from_bytes(stream.read(8), "little")
        prepared.append((recording, metadata, wire_checksum))

    output_dir = workspace / "replays"
    output_dir.mkdir(exist_ok=True)
    manifests = output_dir / "manifests"
    if output_dir.resolve() != output_dir:
        raise OSError("Replay directory is outside the evaluation workspace")
    manifests.mkdir(exist_ok=True)
    if manifests.resolve() != manifests:
        raise OSError("Replay manifest directory is outside the evaluation workspace")
    artifacts = []
    for recording, metadata, wire_checksum in prepared:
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
            **metadata,
            "path": artifact.as_posix(),
            "kind": "replay",
            "format": "rts-vox/rtslab01",
            "sha256": sha256,
            "wire_checksum": f"{wire_checksum:016x}",
        })
    publication_id = uuid.uuid4().hex
    payload = (json.dumps({"schema": 1, "publication_id": publication_id,
                           "producer": producer, "artifacts": artifacts},
                          ensure_ascii=False, allow_nan=False, indent=2) + "\n").encode("utf-8")
    for destination in (manifests / f"{publication_id}.json", workspace / "looplab-artifacts.json"):
        pending = staging / destination.name
        pending.write_bytes(payload)
        pending.replace(destination)
    return publication_id, hashlib.sha256(payload).hexdigest()


def score(args) -> dict:
    arena_family = getattr(args, "arena_family", None)
    if arena_family and (args.trainer != "battle" or args.arena_seed is None):
        raise ValueError("--arena-family требует scorer battle с отдельным --arena-seed")
    model = args.model.resolve()
    worker = args.worker.resolve()
    if not model.is_file() or model.stat().st_size == 0 or not worker.is_file():
        raise ValueError("Нужны существующие непустые model.ron и worker")
    report = args.report.resolve() if args.report else model.parent / "looplab-validation.csv"
    command = [str(worker), "--benchmark", str(model)]
    if args.trainer == "walking":
        command.extend(["--csv", str(report), "--threads", str(args.threads)])
        if getattr(args, "engine_courses", False):
            command.append("--engine-courses")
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
            str(args.variants if arena_family else 5 * args.variants),
            "--arena-seed",
            str(args.arena_seed),
            "--variants-per-family",
            str(args.variants),
            "--threads",
            str(args.threads),
        ]
        if arena_family:
            command.extend(["--arena-family", arena_family])
    else:
        raise ValueError(f"Неизвестный тренер: {args.trainer}")
    env = {
        **os.environ,
        "RTS_ML_THREADS": str(args.threads),
        "RAYON_NUM_THREADS": str(args.threads),
    }
    workspace = Path.cwd()
    capture = args.trainer == "battle" and args.publish_replays
    staging = nullcontext()
    if capture:
        try:
            (workspace / "looplab-artifacts.json").unlink(missing_ok=True)
            staging = TemporaryDirectory(prefix="rts-replays-", dir=workspace)
        except OSError as error:
            print(f"Запись боёв недоступна: {error}", file=sys.stderr)
    env.pop("RTS_ML_REPLAY_DIR", None)
    with staging as directory:
        if directory:
            env["RTS_ML_REPLAY_DIR"] = str(Path(directory).resolve())
        result = measure(args, command, env, workspace, model, worker, report, directory)
    if arena_family:
        result["arena_family"] = arena_family
    return result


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
        engine_courses = args.trainer == "walking" and getattr(args, "engine_courses", False)
        if engine_courses and any("ml_arrived" not in row for row in rows):
            raise ValueError("Воркер вернул отчёт без зачётных трасс")
        key = "ml_score" if args.trainer == "walking" else "v5_score"
        metric = finite_mean(rows, key)
        metric_name = f"{args.trainer}_holdout_score"
        if engine_courses:
            metric_name = "walking_engine_holdout_score"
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
            publication = publish_replays(workspace, Path(staging), report, producer, args.arena_seed)
            if publication:
                result["artifact_manifest"] = "looplab-artifacts.json"
                result["artifact_manifest_id"], result["artifact_manifest_sha256"] = publication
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
    result.add_argument("--engine-courses", action="store_true")
    result.add_argument("--arena-seed", type=int)
    result.add_argument("--arena-family", choices=("tanks10",))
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
