#!/usr/bin/env python3
"""Launch the existing trainers with isolated outputs and a live event stream."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time
import traceback
import uuid
from datetime import datetime, timezone
from importlib import metadata

from ml_lab_events import stage, terminal
import ml_lab_engine as engine

ROOT = Path(__file__).resolve().parent.parent
CATALOG = engine.load_catalog()


def manifest(path, data):
    temp = path.with_suffix(".tmp")
    temp.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    temp.replace(path)


def terminate_tree(process):
    if process.poll() is not None:
        return
    if os.name == "nt":
        try:
            subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False,
                           creationflags=subprocess.CREATE_NO_WINDOW, timeout=5)
        except (OSError, subprocess.TimeoutExpired):
            pass
    else:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    if process.poll() is None:
        process.kill()
    process.wait()


def make_command(args, entry, directory, worker, base):
    return engine.command_for(args.resolved, entry, directory, worker, base)


def run(args, reinforcement=False):
    entry = CATALOG[args.trainer]
    now = datetime.now(timezone.utc)
    battle_rl = reinforcement and args.trainer == "battle"
    trainer_name = f"{args.trainer}-rl" if reinforcement else args.trainer
    name = f"{now:%Y%m%d-%H%M%S}-{trainer_name}-{uuid.uuid4().hex[:8]}"
    runs = Path(os.environ.get("RTS_ML_RUNS", ROOT / "out/ml-lab"))
    directory = (args.run_dir or runs / name).resolve()
    directory.mkdir(parents=True, exist_ok=False)
    print(directory, flush=True)
    os.environ["RTS_ML_RUN"] = str(directory)
    for key in ("RTS_ML_THREADS", "OMP_NUM_THREADS", "MKL_NUM_THREADS", "OPENBLAS_NUM_THREADS"):
        os.environ[key] = str(args.threads)
    os.environ["PYTHONIOENCODING"] = "utf-8"

    suffix = ".exe" if os.name == "nt" else ""
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    worker = target / "sim-test" / (entry["worker"] + suffix)
    source_base = None
    base = None
    if battle_rl:
        release_worker = target / "release" / worker.name
        worker = (args.worker or (worker if worker.is_file() else release_worker)).resolve()
        source_base = ROOT / "data/battle-ai-ml.ron"
        base = directory / "base.ron"
        iterations, variants = (4, 3) if args.profile == "full" else (2, 1)
        verify_seeds = [20261241, 20261242, 20261243] if args.profile == "full" else [20261241]
        parameters = {"seed": 20261208, "preset": args.profile, "iterations": iterations, "variants": variants,
                      "watch_every": 1, "tanks10": True, "exploration": 750, "paired_reward": True,
                      "dense_reward": True, "verify_seeds": verify_seeds}
        cmd = [sys.executable, "-u", str(ROOT / "scripts/train_battle_meta_rl.py"),
               "--managed", "--rust-bin", str(worker), "--watch-dir", str(directory),
               "--out", str(directory / "policy.tsv"), "--tanks10", "--opening-only",
               "--seed", str(parameters["seed"]), "--iterations", str(iterations), "--variants", str(variants),
               "--exploration", str(parameters["exploration"]), "--threads", str(args.threads),
               "--paired-reward", "--dense-reward"]
        for seed in verify_seeds:
            cmd.extend(("--verify-seed", str(seed)))
        cmd.append(str(base))
        outputs = ("policy.tsv",)
    elif reinforcement:
        release_worker = target / "release" / worker.name
        worker = (args.worker or (release_worker if release_worker.is_file() else worker)).resolve()
        episodes = 96 if args.profile == "full" else 24
        parameters = {"seed": 20261205, "episodes": episodes, "watch_every": 6,
                      "engine_courses": True, "rl_live_commands": True, "curriculum": "varied"}
        cmd = [sys.executable, "-u", str(ROOT / "scripts/train_walking_rl.py"),
               "--managed", "--worker", str(worker), "--run-dir", str(directory),
               "--episodes", str(episodes), "--threads", str(args.threads),
               "--seed", str(parameters["seed"]), "--curriculum", parameters["curriculum"], "--method", "auto"]
        outputs = ("policy.json", "evaluation.csv")
    else:
        worker = (args.worker or worker).resolve()
        source_base = args.base_ron or (ROOT / "data/walking-ml.ron" if args.trainer == "navigation" else None)
        base = directory / "base.ron" if source_base else None
        cmd = make_command(args, entry, directory, worker, base)
        parameters = args.resolved["parameters"]
        outputs = ("model.ron",)
    info = {"schema": 1, "id": directory.name, "trainer": args.trainer,
            "profile": "self-play" if battle_rl else args.profile,
            "started_at": now.isoformat(), "seed": parameters.get("seed", entry["seed"]),
            "threads": args.threads, "python": sys.version.split()[0], "command": cmd,
            "parameters": parameters, "base_sha256": None}
    if not reinforcement:
        info["experiment"] = args.resolved
    if looplab := os.environ.get("RTS_ML_LOOPLAB_METADATA"):
        manifest(directory / "looplab.json", json.loads(looplab))
    manifest(directory / "run.json", info)
    stage("prepare", "Подготовка Python и симулятора")
    process = None
    heartbeat = directory / "runner.heartbeat"
    stop_request = directory / "stop.request"
    try:
        heartbeat.touch()
        if stop_request.exists():
            raise KeyboardInterrupt
        required_packages = ("numpy",) if battle_rl else () if reinforcement else ("torch", "numpy", "cma")
        versions = {package: metadata.version(package) for package in required_packages}
        if not worker.is_file():
            raise FileNotFoundError(f"Нет {worker}. Соберите: cargo build --profile sim-test -p sim-core --bin {entry['worker']}")
        if base:
            contents = source_base.read_bytes()
            base.write_bytes(contents)
            info["base_sha256"] = hashlib.sha256(contents).hexdigest()
            if battle_rl:
                parameters["packs"] = [{"path": str(source_base), "snapshot": base.name,
                                         "sha256": info["base_sha256"]}]
        info["packages"] = versions
        info["worker_sha256"] = hashlib.sha256(worker.read_bytes()).hexdigest()
        manifest(directory / "run.json", info)
        if stop_request.exists():
            raise KeyboardInterrupt
        with (directory / "trainer.log").open("wb") as log:
            flags = {"creationflags": subprocess.CREATE_NO_WINDOW} if os.name == "nt" else {"start_new_session": True}
            process = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.DEVNULL, stdout=log,
                                       stderr=subprocess.STDOUT, **flags)
            next_heartbeat = time.monotonic()
            while True:
                try:
                    code = process.wait(0.25)
                    break
                except subprocess.TimeoutExpired:
                    if stop_request.exists():
                        raise KeyboardInterrupt
                    now = time.monotonic()
                    if now >= next_heartbeat:
                        heartbeat.touch()
                        next_heartbeat = now + 3
        if code == 130 and stop_request.exists():
            raise KeyboardInterrupt
        if code != 0:
            raise RuntimeError(f"Тренер завершился с кодом {code}. Подробности в trainer.log.")
        for output in outputs:
            if not (directory / output).is_file():
                raise RuntimeError(f"Тренер завершился без {output}.")
        terminal("complete", "Модель и отчёты сохранены в папке прогона")
        return 0
    except KeyboardInterrupt:
        if process is not None:
            terminate_tree(process)
        terminal("cancelled", "Остановлено пользователем")
        return 130
    except Exception as error:
        if process is not None:
            terminate_tree(process)
        if isinstance(error, metadata.PackageNotFoundError):
            message = (f"В выбранном Python отсутствует {error.name}. Нужен numpy для боевой самоигры."
                       if battle_rl else f"В выбранном Python отсутствует {error.name}. Нужны torch, numpy и cma.")
        else:
            message = str(error)
        with (directory / "trainer.log").open("a", encoding="utf-8") as log:
            traceback.print_exc(file=log)
        terminal("failed", message)
        print(message, file=sys.stderr)
        return 1


def dry_run(args):
    entry = CATALOG[args.trainer]
    runs = Path(os.environ.get("RTS_ML_RUNS", ROOT / "out/ml-lab"))
    directory = (args.run_dir or runs / f"dry-run-{args.trainer}").resolve()
    suffix = ".exe" if os.name == "nt" else ""
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    worker = (args.worker or target / "sim-test" / (entry["worker"] + suffix)).resolve()
    source_base = args.base_ron or (ROOT / "data/walking-ml.ron" if args.trainer == "navigation" else None)
    base = directory / "base.ron" if source_base else None
    command = make_command(args, entry, directory, worker, base)
    print(json.dumps({"run_dir": str(directory), **args.resolved, "command": command},
                     ensure_ascii=False, indent=2))
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="command", required=True)
    subs.add_parser("list", help="Show the trainer catalog")
    launch = subs.add_parser("run")
    launch.add_argument("trainer", choices=CATALOG, nargs="?")
    launch.add_argument("--experiment", "--config", dest="experiment_file", type=Path,
                        help="JSON experiment; relative paths are resolved from the project root")
    launch.add_argument("--set", dest="assignments", action="append", default=[], metavar="NAME=VALUE",
                        help="Override a core or catalog-defined trainer parameter")
    launch.add_argument("--profile", choices=("quick", "full"))
    launch.add_argument("--run-dir", type=Path)
    launch.add_argument("--worker", type=Path)
    launch.add_argument("--threads", type=int, choices=range(1, 5))
    launch.add_argument("--epochs", type=int)
    launch.add_argument("--generations", type=int)
    launch.add_argument("--population", type=int)
    launch.add_argument("--base-ron", type=Path)
    launch.add_argument("--tune-motor", action=argparse.BooleanOptionalAction, default=None,
                        help="Train NavHead and multi-leg MotorHead jointly")
    launch.add_argument("--dry-run", action="store_true", help="Validate and print the resolved command without running")
    rl_commands = {"run-walking-rl": ("walking", "Learn walking recovery actions in the game simulator"),
                   "run-battle-rl": ("battle", "Learn opening tactics in tank self-play")}
    for name, (_, help_text) in rl_commands.items():
        reinforcement = subs.add_parser(name, help=help_text)
        reinforcement.add_argument("--profile", choices=("quick", "full"), default="quick")
        reinforcement.add_argument("--run-dir", type=Path)
        reinforcement.add_argument("--worker", type=Path)
        reinforcement.add_argument("--threads", type=int, choices=range(1, 5), default=2)
    args = parser.parse_args()
    if args.command == "list":
        print(json.dumps(list(CATALOG.values()), ensure_ascii=True, indent=2))
        return 0
    if args.command in rl_commands:
        args.trainer = rl_commands[args.command][0]
        return run(args, reinforcement=True)
    try:
        spec = engine.load_experiment(args.experiment_file) if args.experiment_file else {}
        if args.trainer:
            if spec.get("trainer") not in {None, args.trainer}:
                raise engine.ExperimentError("Тренер в команде не совпадает с файлом эксперимента")
            spec["trainer"] = args.trainer
        if not spec.get("trainer"):
            raise engine.ExperimentError("Укажите тренер или --experiment")
        if args.profile:
            spec["profile"] = args.profile
        entry = CATALOG.get(spec["trainer"], {})
        parameters = dict(spec.get("parameters", {}))
        for assignment in args.assignments:
            name, value = engine.parse_assignment(assignment, entry)
            parameters[name] = value
        for name in ("epochs", "generations", "population", "threads"):
            value = getattr(args, name)
            if value is not None:
                parameters[name] = value
        if args.base_ron is not None:
            parameters["base_ron"] = str(args.base_ron)
        if args.tune_motor is not None:
            parameters["tune_motor"] = args.tune_motor
        spec["parameters"] = parameters
        args.resolved = engine.normalize_experiment(spec, CATALOG)
        resolved = args.resolved["parameters"]
        args.trainer = args.resolved["trainer"]
        args.profile = args.resolved["profile"]
        for name in ("epochs", "generations", "population", "threads"):
            setattr(args, name, resolved[name])
        args.base_ron = Path(resolved["base_ron"]) if "base_ron" in resolved else None
        args.tune_motor = resolved.get("tune_motor", False)
    except engine.ExperimentError as error:
        launch.error(str(error))
    if args.dry_run:
        return dry_run(args)
    return run(args)


if __name__ == "__main__":
    raise SystemExit(main())
