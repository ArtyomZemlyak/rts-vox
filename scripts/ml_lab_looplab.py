#!/usr/bin/env python3
"""Run RTS ML candidates through LoopLab without coupling the game to its UI or engine."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import uuid

import ml_lab_engine as engine

ROOT = Path(__file__).resolve().parent.parent
EXPERIMENT_FILE = "looplab-experiment.json"


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def python_for_training() -> str:
    configured = os.environ.get("RTS_ML_PYTHON")
    if configured:
        return configured
    local = ROOT / ".venv-ml" / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
    return str(local) if local.is_file() else sys.executable


def resolve_experiment(args) -> dict:
    catalog = engine.load_catalog()
    spec = engine.load_experiment(args.experiment) if args.experiment else {"trainer": args.trainer}
    if args.profile:
        spec["profile"] = args.profile
    trainer = spec.get("trainer")
    if trainer not in catalog:
        raise engine.ExperimentError(f"Неизвестный тренер: {trainer}")
    entry = catalog[trainer]
    parameters = dict(spec.get("parameters", {}))
    for assignment in args.set:
        name, value = engine.parse_assignment(assignment, entry)
        parameters[name] = value
    spec["parameters"] = parameters
    return engine.normalize_experiment(spec, catalog)


def portable_experiment(resolved: dict) -> dict:
    return {
        key: resolved[key]
        for key in ("schema", "trainer", "profile", "name", "parameters")
    }


def worker_path(root: Path, entry: dict) -> Path:
    suffix = ".exe" if os.name == "nt" else ""
    return root / (entry["worker"] + suffix)


def build_task(
    resolved: dict,
    catalog: dict[str, dict],
    *,
    repo: Path = ROOT,
    worker_root: Path | None = None,
    validation_seed: int | None = None,
    host_dir: Path | None = None,
) -> dict:
    trainer = resolved["trainer"]
    if trainer not in {"walking", "navigation", "battle"}:
        raise engine.ExperimentError(f"Для {trainer} нужен отдельный scorer LoopLab")
    if validation_seed is not None and (trainer != "battle" or not 0 <= validation_seed <= 2_147_483_647):
        raise engine.ExperimentError("validation_seed для battle должен быть в диапазоне 0..2147483647")
    entry = catalog[trainer]
    workers = (worker_root or repo / "target" / "sim-test").resolve()
    worker = worker_path(workers, entry)
    python = python_for_training()
    score = [
        python,
        str(host_directory(repo, host_dir) / "ml_lab_host_score.py"),
        "%subject%",
        "--trainer",
        trainer,
        "--worker",
        str(worker),
    ]
    if trainer == "navigation":
        base = resolved["parameters"].get("base_ron", "data/walking-ml.ron")
        score.extend(["--base-ron", str((repo / base).resolve())])
    if validation_seed is not None:
        score.extend(["--arena-seed", str(validation_seed)])
    needs_gpu = resolved["parameters"].get("qat_device") == "cuda"
    fit_stage = {
        "name": "fit",
        "role": "training",
        "command": [
            python,
            "scripts/ml_lab_looplab.py",
            "fit",
            "--experiment",
            EXPERIMENT_FILE,
        ],
        "timeout": 7200,
        "expect": {"files": ["ml-run/model.ron"]},
        "gpus": 1 if needs_gpu else 0,
    }
    return {
        "goal": (
            f"Улучшить {trainer} в rts-vox через измеренные эксперименты. "
            f"Создайте {EXPERIMENT_FILE} со schema=1, trainer={trainer!r}, profile и parameters. "
            "Меняйте только разрешённые файлы. Не меняйте scorer, worker и протокол журнала. "
            "Используйте run_progress, result_notices и публикуйте интерпретацию после измерения. "
            "Не называйте встроенную проверку независимым финальным тестом."
        ),
        "direction": "max",
        "repo": str(repo.resolve()),
        "seed_mode": "tracked",
        "edit_surface": [
            EXPERIMENT_FILE,
            "scripts/" + entry["script"],
            "scripts/quant_screlu.py",
            "scripts/ml_lab_catalog.json",
            "data/*.ron",
            "data/units/*.ron",
        ],
        "protect": [
            "scripts/ml-lab.py",
            "scripts/ml_lab_engine.py",
            "scripts/ml_lab_events.py",
            "scripts/ml_lab_looplab.py",
            "scripts/ml_lab_host_score.py",
            "scripts/score_battle_ai_ml.py",
            "data/walking-ml.ron",
            "data/battle-ai-ml.ron",
            "crates/**",
        ],
        "references": [{"name": worker.name, "path": str(worker), "mount": True}],
        "cmd": {
            "stages": [fit_stage],
            "metric": {
                "kind": "stdout_json",
                "key": "metric",
                "subject_glob": ["ml-run/model.ron"],
            },
            "host_scorer": {
                "command": score,
                "timeout": 1800,
                "env": {"RTS_ML_BATTLE_POLICY_VERSION": str(resolved["parameters"].get("policy_version", 1))},
                "metric": {"kind": "stdout_json", "key": "metric"},
            },
            "python": python,
        },
    }


def fit(args) -> dict:
    workdir = Path.cwd().resolve()
    resolved = engine.normalize_experiment(engine.load_experiment(args.experiment), engine.load_catalog())
    entry = engine.load_catalog()[resolved["trainer"]]
    run_dir = workdir / "ml-run"
    if run_dir.exists():
        raise engine.ExperimentError("ml-run уже существует; не перезапускаю обучение поверх старого артефакта")
    mounted_worker = worker_path(workdir, entry)
    if args.worker is not None:
        worker = args.worker
    elif mounted_worker.is_file():
        worker = mounted_worker
    elif os.environ.get("LOOPLAB_EVAL_WORKDIR"):
        raise engine.ExperimentError(
            f"LoopLab не смонтировал фиксированный worker {mounted_worker.name}; "
            "кандидатский target/sim-test не используется как fallback"
        )
    else:
        worker = worker_path(workdir / "target" / "sim-test", entry)
    command = [
        sys.executable,
        str(workdir / "scripts" / "ml-lab.py"),
        "run",
        "--experiment",
        str(Path(args.experiment).resolve()),
        "--run-dir",
        str(run_dir),
        "--worker",
        str(worker),
    ]
    result = subprocess.run(command, cwd=workdir, check=False)
    if result.returncode != 0:
        raise RuntimeError(f"Тренер завершился с кодом {result.returncode}; см. ml-run/trainer.log")
    model = run_dir / "model.ron"
    if not model.is_file() or model.stat().st_size == 0:
        raise RuntimeError("Тренер не создал ml-run/model.ron")
    return {
        "status": "complete",
        "trainer": resolved["trainer"],
        "run_dir": str(run_dir),
        "model": "ml-run/model.ron",
        "model_sha256": digest(model),
    }


def host_directory(repo: Path, configured: Path | None = None) -> Path:
    return (configured or repo.resolve().parent / ".looplab-rts-vox" / "host").resolve()


def materialize_host(repo: Path, configured: Path | None = None) -> Path:
    directory = host_directory(repo, configured)
    if directory.is_relative_to(repo.resolve()):
        raise engine.ExperimentError("host-scorer LoopLab должен находиться вне репозитория игры")
    directory.mkdir(parents=True, exist_ok=True)
    for name in ("ml_lab_host_score.py", "score_battle_ai_ml.py"):
        source = repo / "scripts" / name
        target = directory / name
        temporary = directory / (name + ".tmp")
        temporary.write_bytes(source.read_bytes())
        temporary.replace(target)
    return directory


def looplab_api(args):
    try:
        from looplab.harness.mcp_server import HarnessAPI
    except ModuleNotFoundError:
        repo = os.environ.get("RTS_LOOPLAB_REPO")
        candidate = Path(repo) if repo else ROOT.parent / "autornd"
        if not (candidate / "looplab" / "harness" / "mcp_server.py").is_file():
            raise RuntimeError("Установите looplab[ui] или задайте RTS_LOOPLAB_REPO") from None
        sys.path.insert(0, str(candidate.resolve()))
        from looplab.harness.mcp_server import HarnessAPI
    url = args.url or os.environ.get("LOOPLAB_HARNESS_URL", "http://127.0.0.1:8765")
    api = HarnessAPI(url, os.environ.get("LOOPLAB_HARNESS_TOKEN", ""), request_dir=args.request_dir)
    if not args.url and not os.environ.get("LOOPLAB_HARNESS_URL") and not os.environ.get("LOOPLAB_HARNESS_TOKEN"):
        api.autostart_root = args.run_root.resolve()
    return api


def start(args) -> tuple[dict, int]:
    resolved = resolve_experiment(args)
    repo = args.repo.resolve()
    host = materialize_host(repo, args.host_dir)
    task = build_task(
        resolved,
        engine.load_catalog(),
        repo=repo,
        worker_root=args.worker_root,
        validation_seed=args.validation_seed,
        host_dir=host,
    )
    worker_exe = Path(task["references"][0]["path"])
    if not args.dry_run and not worker_exe.is_file():
        raise RuntimeError(
            f"Не найден собранный Rust-воркер {worker_exe.name} в {worker_exe.parent}; "
            f"соберите его через scripts/cargo-local.ps1 build --jobs 2 --profile sim-test -p sim-core --bin {worker_exe.stem}"
        )
    key = f"rts-vox:{resolved['trainer']}:{uuid.uuid4().hex}"
    api = looplab_api(args)
    from looplab.harness import composite

    launched = composite.start_run(
        api,
        task=task,
        key=key,
        settings={"max_nodes": args.max_nodes, "eval_parallel": 1},
        dry_run=args.dry_run,
    )
    result = {"status": "validated" if args.dry_run else "started", "launch": launched}
    code = 0 if launched.get("ok") else 1
    if code == 0 and not args.dry_run:
        needs_gpu = resolved["parameters"].get("qat_device") == "cuda"
        submitted = composite.submit_experiment(
            api,
            launched["run_id"],
            launched["generation"],
            key=f"{key}:initial",
            idea={"operator": "improve", "rationale": "Начальная постановка из ML-панели rts-vox"},
            files={EXPERIMENT_FILE: json.dumps(portable_experiment(resolved), ensure_ascii=False, indent=2)},
            job_role="fit",
            resources={"gpus": 1 if needs_gpu else 0},
        )
        result["submission"] = submitted
        result["status"] = "submitted" if submitted.get("ok") else "started"
        code = 0 if submitted.get("ok") else 1
        if code == 0 and args.open:
            import webbrowser

            webbrowser.open(launched["ui_url"])
    return result, code


def write_json(path: Path, data: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix(path.suffix + ".tmp")
    temporary.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    temporary.replace(path)


def main() -> int:
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
        sys.stderr.reconfigure(encoding="utf-8")
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="command", required=True)
    for name in ("task", "start"):
        sub = subs.add_parser(name)
        sub.add_argument("trainer", nargs="?", choices=("walking", "navigation", "battle"))
        sub.add_argument("--repo", type=Path, default=ROOT)
        sub.add_argument("--experiment", type=Path)
        sub.add_argument("--profile", choices=("quick", "full"))
        sub.add_argument("--set", action="append", default=[])
        sub.add_argument("--worker-root", type=Path)
        sub.add_argument("--host-dir", type=Path)
        sub.add_argument("--validation-seed", type=int)
        if name == "task":
            sub.add_argument("--out", type=Path)
        else:
            sub.add_argument("--url")
            sub.add_argument("--run-root", type=Path, default=ROOT / "out" / "looplab" / "runs")
            sub.add_argument("--request-dir", type=Path, default=ROOT / "out" / "looplab" / "harness-requests")
            sub.add_argument("--launch-report", type=Path, default=ROOT / "out" / "looplab" / "last-launch.json")
            sub.add_argument("--max-nodes", type=int, choices=range(1, 65), default=4)
            sub.add_argument("--dry-run", action="store_true")
            sub.add_argument("--open", action="store_true")
    fit_parser = subs.add_parser("fit")
    fit_parser.add_argument("--experiment", type=Path, required=True)
    fit_parser.add_argument("--worker", type=Path)
    score_parser = subs.add_parser("score")
    score_parser.add_argument("model", type=Path)
    score_parser.add_argument("--trainer", choices=("walking", "navigation", "battle"), required=True)
    score_parser.add_argument("--worker", type=Path, required=True)
    score_parser.add_argument("--report", type=Path)
    score_parser.add_argument("--base-ron", type=Path)
    score_parser.add_argument("--arena-seed", type=int)
    score_parser.add_argument("--variants", type=int, choices=range(1, 9), default=1)
    score_parser.add_argument("--threads", type=int, choices=range(1, 5), default=2)
    args = parser.parse_args()
    try:
        if args.command == "task":
            resolved = resolve_experiment(args)
            task = build_task(
                resolved,
                engine.load_catalog(),
                repo=args.repo.resolve(),
                worker_root=args.worker_root,
                validation_seed=args.validation_seed,
                host_dir=args.host_dir,
            )
            result, code = {"task": task, "experiment": portable_experiment(resolved)}, 0
            if args.out:
                write_json(args.out, result)
        elif args.command == "start":
            result, code = start(args)
            write_json(args.launch_report, result)
        elif args.command == "fit":
            result, code = fit(args), 0
        else:
            import ml_lab_host_score

            result, code = ml_lab_host_score.score(args), 0
        print(json.dumps(result, ensure_ascii=False, allow_nan=False))
        return code
    except Exception as error:
        failure = {"status": "failed", "error": str(error)}
        report_path = getattr(args, "launch_report", None)
        if report_path is not None:
            try:
                write_json(report_path, failure)
            except OSError:
                pass
        print(json.dumps(failure, ensure_ascii=False), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
