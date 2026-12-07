#!/usr/bin/env python3
"""Run RTS ML candidates through LoopLab without coupling the game to its UI or engine."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
from urllib.parse import quote
import uuid

import ml_lab_engine as engine

ROOT = Path(__file__).resolve().parent.parent
EXPERIMENT_FILE = "looplab-experiment.json"
EDITABLE_NAME = "rts-vox"
SCORE_MODEL = "looplab-model.ron"
SCORE_SUBJECT = f"{EDITABLE_NAME}/{SCORE_MODEL}"
SEED_EXCLUDE = ("target/**", "**/*.exe", "**/*.pdb", "out/**")
REPORT_OVERVIEW_FIELDS = (
    "summary", "objective", "recommendation", "key_findings", "evidence", "limitations", "next_steps",
)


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
    score_only: bool = False,
    freeze_inputs: bool = False,
) -> dict:
    trainer = resolved["trainer"]
    if trainer not in {"walking", "navigation", "battle"}:
        raise engine.ExperimentError(f"Для {trainer} нужен отдельный scorer LoopLab")
    if validation_seed is not None and (trainer != "battle" or not 0 <= validation_seed <= 2_147_483_647):
        raise engine.ExperimentError("validation_seed для battle должен быть в диапазоне 0..2147483647")
    entry = catalog[trainer]
    workers = (worker_root or repo / "target" / "sim-test").resolve()
    worker = worker_path(workers, entry)
    host = host_directory(repo, host_dir)
    python = python_for_training()
    if freeze_inputs:
        if host.is_relative_to(repo.resolve()):
            raise engine.ExperimentError("host-scorer LoopLab должен находиться вне репозитория игры")
        if not worker.is_file():
            raise RuntimeError(
                f"Не найден собранный Rust-воркер {worker.name} в {worker.parent}; "
                f"соберите его через scripts/cargo-local.ps1 build --jobs 2 --profile sim-test -p sim-core --bin {worker.stem}"
            )
        if not score_only and Path(shutil.which(python) or python).resolve().is_relative_to(repo.resolve()):
            raise RuntimeError(
                "Укажите в RTS_ML_PYTHON интерпретатор с torch, numpy и cma вне репозитория игры. "
                "Loop Lab закрывает кандидатам чтение исходного дерева, включая локальное .venv-ml."
            )
        worker = freeze_input(host, worker)
    score = [
        python,
        str(host / "ml_lab_host_score.py"),
        "%subject%",
        "--trainer",
        trainer,
        "--worker",
        str(worker),
    ]
    if trainer == "walking" and resolved["parameters"].get("engine_courses"):
        score.append("--engine-courses")
    if trainer == "navigation":
        base = (repo / resolved["parameters"].get("base_ron", "data/walking-ml.ron")).resolve()
        score.extend(["--base-ron", str(freeze_input(host, base) if freeze_inputs else base)])
    if trainer == "battle":
        score.append("--publish-replays")
        parameters = resolved["parameters"]
        if parameters.get("arena_family") == "tanks10":
            training_seed = parameters["arena_seed"]
            if validation_seed is None:
                validation_seed = training_seed ^ (1 << 30)
            if validation_seed == training_seed:
                raise engine.ExperimentError("Для проверки 10×10 нужен seed, отличный от обучающего")
            score.extend(["--arena-family", "tanks10", "--variants", "2"])
    if validation_seed is not None:
        score.extend(["--arena-seed", str(validation_seed)])
    fit_stage = {
        "name": "fit",
        "role": "training",
        "command": [
            python,
            f"{EDITABLE_NAME}/scripts/ml_lab_looplab.py",
            "fit",
            "--experiment",
            f"{EDITABLE_NAME}/{EXPERIMENT_FILE}",
            "--repo-root",
            EDITABLE_NAME,
        ],
        "timeout": 7200,
        "expect": {"files": ["ml-run/model.ron"]},
    }
    if score_only:
        goal = f"Compare ready-made {trainer} models with the fixed RTS scorer."
        surface = [SCORE_MODEL]
    else:
        goal = (
            f"Улучшить {trainer} в rts-vox через измеренные эксперименты. "
            f"Создайте {EXPERIMENT_FILE} со schema=1, trainer={trainer!r}, profile и parameters. "
            "Меняйте только разрешённые файлы. Не меняйте scorer, worker и протокол журнала. "
            "Используйте run_progress, result_notices и публикуйте интерпретацию после измерения. "
            "Не называйте встроенную проверку независимым финальным тестом."
        )
        surface = [
            EXPERIMENT_FILE,
            "scripts/" + entry["script"],
            "scripts/quant_screlu.py",
            "scripts/ml_lab_catalog.json",
            "data/*.ron",
            "data/units/*.ron",
        ]
    return {
        "goal": goal,
        "direction": "max",
        "editables": [{
            "name": EDITABLE_NAME,
            "path": str(repo.resolve()),
            "surface": surface,
            "seed_mode": "tracked",
            "seed_exclude": list(SEED_EXCLUDE),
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
        }],
        # Only fit needs the worker inside the node. The fixed host scorer
        # already reads the worker from its external absolute path.
        "references": [{"name": worker.name, "path": str(worker), "mount": not score_only}],
        "cmd": {
            "stages": [] if score_only else [fit_stage],
            "metric": {
                "kind": "stdout_json",
                "key": "metric",
                "subject_glob": [SCORE_SUBJECT if score_only else "ml-run/model.ron"],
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


def start_task(composite, api, *, task: dict, key: str, settings: dict, dry_run: bool) -> dict:
    """Retry only a schema refusal at preflight, before any run is started."""
    result = composite.start_run(api, task=task, key=key, settings=settings, dry_run=dry_run)
    steps = result.get("steps", [])
    if result.get("ok") or not steps or steps[-1].get("step") != "preflight":
        return result
    editable = task["editables"][0]
    errors = json.dumps([result.get("message"), result.get("field_errors")]).lower()
    if "seed_exclude" not in editable or "seed_exclude" not in errors or not any(
        reason in errors for reason in ("unknown", "unexpected", "extra", "unrecognized")
    ):
        return result
    compatible = {k: v for k, v in editable.items() if k != "seed_exclude"}
    result = composite.start_run(
        api, task={**task, "editables": [compatible]}, key=key, settings=settings, dry_run=dry_run,
    )
    if result.get("ok"):
        return {**result, "omitted_editable_fields": ["seed_exclude"]}
    return result


def fit_attempt(workspace: Path, node_dir: Path | None) -> int | None:
    eval_workdir = os.environ.get("LOOPLAB_EVAL_WORKDIR")
    if node_dir != workspace or not eval_workdir or Path(eval_workdir).resolve() != workspace:
        return None
    receipt = workspace / ".looplab-metrics-attempt.json"
    if not receipt.is_file() or receipt.is_symlink():
        return None
    with receipt.open("rb") as stream:
        payload = stream.read(8193)
    if len(payload) > 8192:
        raise engine.ExperimentError("Слишком большой номер попытки LoopLab")
    attempt = json.loads(payload)["attempt"]
    if type(attempt) is not int or attempt < 0:
        raise engine.ExperimentError("Некорректный номер попытки LoopLab")
    return attempt


def prepare_fit_directory(run_dir: Path, metadata: dict) -> None:
    attempt = metadata.get("attempt")
    if attempt is not None:
        request = run_dir.with_name(f".rts-fit-attempt-{attempt}")
        try:
            request.touch(exist_ok=False)
        except FileExistsError as error:
            raise engine.ExperimentError(f"Выполнение попытки LoopLab {attempt} уже запрашивалось") from error
    if not run_dir.exists() and not run_dir.is_symlink():
        return
    if not attempt or run_dir.is_symlink() or not run_dir.is_dir():
        raise engine.ExperimentError("ml-run уже существует; требуется новая попытка LoopLab")
    sidecar = run_dir / "looplab.json"
    if sidecar.is_file():
        previous = read_json(sidecar)
        prior_attempt = previous.get("attempt", 0)
        if (previous.get("campaign") != metadata["campaign"] or previous.get("node") != metadata["node"]
                or type(prior_attempt) is not int or not 0 <= prior_attempt < attempt):
            raise engine.ExperimentError("Существующий ml-run не относится к предыдущей попытке этого узла")
        archive = run_dir.with_name(f"ml-run-attempt-{prior_attempt}")
    else:
        # A stopped fit may have created its directory before publishing the metadata.
        archive = run_dir.with_name(f"ml-run-before-attempt-{attempt}")
    if archive.exists() or archive.is_symlink():
        raise engine.ExperimentError(f"Архив попытки уже существует: {archive.name}")
    run_dir.rename(archive)


def fit_metadata(workspace: Path) -> dict:
    node_dir = next((path for path in (workspace, *workspace.parents)
                     if path.parent.name == "nodes" and path.name.startswith("node_")
                     and path.name[5:].isdigit()), None)
    metadata = {}
    if node_dir is not None:
        metadata.update(campaign=node_dir.parent.parent.name, node=int(node_dir.name[5:]))
    if value := os.environ.get("LOOPLAB_EVAL_WORKDIR"):
        metadata["eval_workdir"] = value
    if (attempt := fit_attempt(workspace, node_dir)) is not None:
        metadata["attempt"] = attempt
    return metadata


def fit(args, repo_root: Path | None = None) -> dict:
    workspace = Path.cwd().resolve()
    workdir = (workspace / repo_root).resolve() if repo_root else workspace
    resolved = engine.normalize_experiment(engine.load_experiment(args.experiment), engine.load_catalog())
    entry = engine.load_catalog()[resolved["trainer"]]
    run_dir = workspace / "ml-run"
    mounted_worker = worker_path(workspace, entry)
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
    metadata = fit_metadata(workspace)
    prepare_fit_directory(run_dir, metadata)
    env = dict(os.environ)
    if metadata:
        env["RTS_ML_LOOPLAB_METADATA"] = json.dumps(metadata)
    result = subprocess.run(command, cwd=workdir, env=env, check=False)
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


def materialize_host(repo: Path, configured: Path | None = None,
                     files=("ml_lab_host_score.py", "score_battle_ai_ml.py")) -> Path:
    directory = host_directory(repo, configured)
    if directory.is_relative_to(repo.resolve()):
        raise engine.ExperimentError("host-scorer LoopLab должен находиться вне репозитория игры")
    scripts = {name: (repo / "scripts" / name).read_bytes() for name in files}
    identity = hashlib.sha256()
    for contents in scripts.values():
        identity.update(hashlib.sha256(contents).digest())
    snapshot = directory / identity.hexdigest()
    for name, contents in scripts.items():
        write_frozen(snapshot / name, contents)
    return snapshot


def freeze_input(host: Path, source: Path) -> Path:
    contents = source.read_bytes()
    frozen = host / "inputs" / hashlib.sha256(contents).hexdigest() / source.name
    write_frozen(frozen, contents, executable=bool(source.stat().st_mode & stat.S_IXUSR))
    return frozen


def write_frozen(path: Path, contents: bytes, *, executable: bool = False) -> None:
    if path.exists():
        if path.read_bytes() != contents or executable and not os.access(path, os.X_OK):
            raise RuntimeError(f"Изменилась зафиксированная копия Loop Lab: {path}")
        return
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as handle:
            temporary = Path(handle.name)
            handle.write(contents)
        if executable and os.name != "nt":
            temporary.chmod(0o700)
        temporary.replace(path)
    except PermissionError:
        if not path.is_file() or path.read_bytes() != contents or executable and not os.access(path, os.X_OK):
            raise
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def import_looplab():
    try:
        from looplab.harness.mcp_server import HarnessAPI
    except ModuleNotFoundError:
        repo = os.environ.get("RTS_LOOPLAB_REPO")
        candidate = Path(repo) if repo else ROOT.parent / "autornd"
        if not (candidate / "looplab" / "harness" / "mcp_server.py").is_file():
            raise RuntimeError("Установите looplab[ui] или задайте RTS_LOOPLAB_REPO") from None
        sys.path.insert(0, str(candidate.resolve()))
        from looplab.harness.mcp_server import HarnessAPI
    return HarnessAPI


def looplab_api(args, *, autostart=True):
    HarnessAPI = import_looplab()
    url = args.url or os.environ.get("LOOPLAB_HARNESS_URL", "http://127.0.0.1:8765")
    api = HarnessAPI(url, os.environ.get("LOOPLAB_HARNESS_TOKEN", ""), request_dir=args.request_dir)
    if autostart and not args.url and not os.environ.get("LOOPLAB_HARNESS_URL") and not os.environ.get("LOOPLAB_HARNESS_TOKEN"):
        api.autostart_root = args.run_root.resolve()
    return api


def stop_active_attempt(composite, api, run_id, generation, *, node_id, attempt, key):
    if not re.fullmatch(r"[a-zA-Z0-9_-]{1,128}", run_id) or min(node_id, attempt) < 0:
        raise ValueError("Некорректный идентификатор попытки LoopLab")
    expected = quote(generation, safe="")
    read = api.request("GET", f"/api/runs/{run_id}/nodes/{node_id}?expected_generation={expected}")
    node = read.get("body")
    if read.get("status") != 200 or read.get("code") or read.get("truncated") or not isinstance(node, dict):
        return {"ok": False, "error": f"LoopLab не подтвердил узел №{node_id} (HTTP {read.get('status')})"}
    if node.get("run_generation") != generation or node.get("attempt") != attempt:
        return {"ok": False, "error": "Попытка LoopLab сменилась. Выберите актуальную попытку."}
    if (node.get("activity") or {}).get("status") != "evaluating":
        return {"ok": False, "error": "Эта попытка LoopLab уже не выполняется."}
    result = composite.stop_node(
        api, run_id, generation, node_id=node_id, generation=attempt, key=key,
        reason="Остановка из лаборатории RTS Vox",
    )
    abort = next((step for step in result.get("steps", []) if step.get("step") == "abort"), {})
    if not abort.get("ok"):
        detail = abort.get("error") or abort.get("detail") or result.get("message") or "Нет подтверждения"
        return {"ok": False, "error": str(detail)[:400]}
    return {
        "ok": True, "run_id": run_id, "node_id": node_id, "attempt": attempt,
        "command": abort.get("id"), "command_status": abort.get("status"),
    }


def submit_eval_arms(composite, api, run_id, generation, *, key, arms, experiment_id=None,
                     experiment=None, dry_run=False):
    if not isinstance(arms, list) or not arms:
        raise ValueError("Provide a non-empty list of evaluation arms")
    if experiment is not None:
        registered_id = experiment["experiment_id"]
        if experiment_id is not None and experiment_id != registered_id:
            raise ValueError("Experiment IDs differ")
        experiment_id = registered_id
    prepared = []
    names = set()
    for arm in arms:
        name = arm["arm"].strip()
        if not name or name in names:
            raise ValueError(f"Empty or duplicate arm name: {name!r}")
        names.add(name)
        idea = dict(arm.get("idea") or {})
        idea.setdefault("operator", "draft")
        idea.setdefault("rationale", f"Evaluate {name}")
        params = dict(idea.get("params") or {})
        params.update(arm=name)
        if experiment_id is not None:
            params["experiment_id"] = experiment_id
        prepared.append({**arm, "arm": name, "idea": {**idea, "params": params}, "job_role": "score"})
    native = getattr(composite, "submit_eval_arms", None)
    if native is not None:
        return native(api, run_id, generation, key=key, arms=prepared, experiment=experiment, dry_run=dry_run)

    submitted = []
    for index, arm in enumerate(prepared):
        body = {k: arm[k] for k in ("files", "code", "deleted", "code_from", "parent_id") if k in arm}
        result = composite.submit_experiment(
            api, run_id, generation, key=f"{key}:arm:{arm['arm']}", idea=arm["idea"],
            experiment=experiment if index == 0 else None, job_role="score", dry_run=dry_run, **body,
        )
        if not result.get("ok"):
            return {**result, "submitted_arms": submitted}
        submitted.append({"arm": arm["arm"], "steps": result.get("steps", [])})
    return {"ok": True, "submitted_arms": submitted, "dry_run": dry_run}


def upload_per_query_slices(composite, api, run_id, generation, *, node_id, action_id, rows,
                            metrics, query_key="id", cluster_key=None, experiment_id=None,
                            arm=None, dry_run=False):
    options = dict(node_id=node_id, metrics=metrics, query_key=query_key, cluster_key=cluster_key,
                   experiment_id=experiment_id, arm=arm, dry_run=dry_run)
    native = getattr(composite, "upload_per_query_slices", None)
    if native is not None:
        return native(
            api, run_id, generation, action_id=action_id, rows=rows, slice_key="family", **options,
        )
    if not rows or not metrics:
        raise ValueError("Provide per-query rows and at least one metric")
    cohorts = {"all": rows}
    for row in rows:
        raw_family = row.get("family")
        family = str(raw_family).strip() if raw_family is not None else ""
        if family and family != "all":
            cohorts.setdefault(family, []).append(row)

    uploaded = []
    with tempfile.TemporaryDirectory(prefix="rts-looplab-slices-") as workdir:
        path = Path(workdir) / "slice.json"
        for label, subset in cohorts.items():
            columns = {query_key: [str(row[query_key]) for row in subset]}
            if cluster_key:
                columns[cluster_key] = [str(row[cluster_key]) for row in subset]
            columns.update({metric: [float(row[metric]) for row in subset] for metric in metrics})
            path.write_text(json.dumps(columns, allow_nan=False), encoding="utf-8")
            result = composite.upload_per_query(
                api, run_id, generation, action_id=f"{action_id}:{label}",
                path=str(path), test_label=label, **options,
            )
            # The older uploader also returns raw HTTP receipts.
            ok = result.get("ok")
            status = result.get("status")
            if not (ok if ok is not None else isinstance(status, int) and 200 <= status < 300):
                return {**result, "ok": False, "uploaded_slices": uploaded}
            uploaded.append(label)
    return {"ok": True, "uploaded_slices": uploaded, "dry_run": dry_run}


def finalize_campaign(composite, api, run_id, generation, *, key, report, dry_run=False):
    native = getattr(composite, "finalize_campaign", None)
    if native is not None:
        return native(api, run_id, generation, key=key, report=report, dry_run=dry_run)
    overview = dict(report.get("campaign_overview") or {})
    overview.update({field: report[field] for field in REPORT_OVERVIEW_FIELDS if field in report})
    return composite.finish_run(
        api, run_id, generation, key=key,
        report={**report, "campaign_overview": overview}, dry_run=dry_run,
    )


def wait_for_looplab(run_dir: Path, target: str, executable: str = "looplab") -> tuple[dict, int]:
    command = [executable, "wait"]
    try:
        help_result = subprocess.run(
            [*command, "--help"], capture_output=True, encoding="utf-8", check=False,
        )
    except FileNotFoundError:
        help_result = None
    if help_result is not None and help_result.returncode == 0:
        if re.search(r"--run-dir\b", help_result.stdout) and re.search(r"--target\b", help_result.stdout):
            command.extend(["--run-dir", str(run_dir), "--target", target])
        elif re.search(r"--node\b", help_result.stdout):
            command.extend([str(run_dir), "--node", target])
        else:
            raise RuntimeError("LoopLab wait has no supported target option")
        completed = subprocess.run(command, capture_output=True, encoding="utf-8", check=False)
        if not completed.stdout.strip():
            raise RuntimeError(completed.stderr.strip() or f"LoopLab wait exited {completed.returncode}")
        return json.loads(completed.stdout), completed.returncode

    import_looplab()
    from looplab.harness.external_attempts import wait_for_target

    result = wait_for_target(run_dir, node_id=int(target))
    return result, int(bool(result.get("timed_out")))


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
        score_only=args.score_only,
        freeze_inputs=not args.dry_run,
    )
    key = f"rts-vox:{resolved['trainer']}:{uuid.uuid4().hex}"
    api = looplab_api(args)
    from looplab.harness import composite

    launched = start_task(
        composite, api,
        task=task,
        key=key,
        settings={"max_nodes": args.max_nodes, "eval_parallel": 1},
        dry_run=args.dry_run,
    )
    result = {"status": "validated" if args.dry_run else "started", "launch": launched}
    code = 0 if launched.get("ok") else 1
    if code == 0 and not args.dry_run and not args.score_only:
        needs_gpu = resolved["parameters"].get("qat_device") == "cuda"
        submitted = composite.submit_experiment(
            api,
            launched["run_id"],
            launched["generation"],
            key=f"{key}:initial",
            idea={
                "operator": "improve",
                "rationale": "Начальная постановка из ML-панели rts-vox",
                "footprint": {"gpus": 1 if needs_gpu else 0},
            },
            files={f"{EDITABLE_NAME}/{EXPERIMENT_FILE}": json.dumps(portable_experiment(resolved), ensure_ascii=False, indent=2)},
            job_role="fit",
        )
        result["submission"] = submitted
        result["status"] = "submitted" if submitted.get("ok") else "started"
        code = 0 if submitted.get("ok") else 1
    if code == 0 and not args.dry_run and args.open:
        import webbrowser

        webbrowser.open(launched["ui_url"])
    return result, code


def write_json(path: Path, data: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix(path.suffix + ".tmp")
    temporary.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    temporary.replace(path)


def add_connection_options(parser):
    parser.add_argument("--url")
    configured_root = os.environ.get("RTS_LOOPLAB_RUNS") or os.environ.get("LOOPLAB_RUN_ROOT")
    parser.add_argument(
        "--run-root",
        type=Path,
        default=Path(configured_root) if configured_root else ROOT / "out" / "looplab" / "runs",
    )
    parser.add_argument("--request-dir", type=Path, default=ROOT / "out" / "looplab" / "harness-requests")


def read_json(path: Path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def sidecar_action(args) -> dict:
    api = looplab_api(args, autostart=args.command != "stop")
    from looplab.harness import composite

    run = (composite, api, args.run_id, args.generation)
    if args.command == "stop":
        return stop_active_attempt(*run, node_id=args.node_id, attempt=args.attempt, key=args.key)
    if args.command == "eval-arms":
        return submit_eval_arms(
            *run, key=args.key, arms=read_json(args.arms), experiment_id=args.experiment_id,
            experiment=read_json(args.experiment) if args.experiment else None, dry_run=args.dry_run,
        )
    if args.command == "upload-slices":
        return upload_per_query_slices(
            *run, node_id=args.node_id, action_id=args.key, rows=read_json(args.rows),
            metrics=read_json(args.metrics), query_key=args.query_key, cluster_key=args.cluster_key,
            experiment_id=args.experiment_id, arm=args.arm, dry_run=args.dry_run,
        )
    return finalize_campaign(*run, key=args.key, report=read_json(args.report), dry_run=args.dry_run)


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
        sub.add_argument("--score-only", action="store_true", help=f"Score existing {SCORE_SUBJECT} models")
        if name == "task":
            sub.add_argument("--out", type=Path)
        else:
            add_connection_options(sub)
            sub.add_argument("--launch-report", type=Path, default=ROOT / "out" / "looplab" / "last-launch.json")
            sub.add_argument("--max-nodes", type=int, choices=range(1, 65), default=4)
            sub.add_argument("--dry-run", action="store_true")
            sub.add_argument("--open", action="store_true")
    for name in ("eval-arms", "upload-slices", "finalize", "stop"):
        sub = subs.add_parser(name)
        sub.add_argument("run_id")
        sub.add_argument("--generation", required=True)
        sub.add_argument("--key", required=True, help="Stable idempotency key for this operation")
        if name != "stop":
            sub.add_argument("--dry-run", action="store_true")
        add_connection_options(sub)
        if name == "eval-arms":
            sub.add_argument("--arms", required=True, type=Path,
                             help=f"JSON list of arms with files mapping {SCORE_SUBJECT} to its RON text")
            sub.add_argument("--experiment", type=Path, help="JSON experiment registration")
            sub.add_argument("--experiment-id", help="Associate arms with an existing experiment")
        elif name == "upload-slices":
            sub.add_argument("--node-id", required=True, type=int)
            sub.add_argument("--rows", required=True, type=Path, help="JSON rows with ID, family and metric values")
            sub.add_argument("--metrics", required=True, type=Path, help="JSON mapping metric names to directions/specs")
            sub.add_argument("--query-key", default="id")
            sub.add_argument("--cluster-key")
            sub.add_argument("--experiment-id")
            sub.add_argument("--arm")
        elif name == "stop":
            sub.add_argument("--node-id", required=True, type=int)
            sub.add_argument("--attempt", required=True, type=int)
            sub.add_argument("--stop-report", required=True, type=Path)
        else:
            sub.add_argument("--report", required=True, type=Path, help="JSON campaign report")
    wait_parser = subs.add_parser("wait")
    wait_parser.add_argument("--run-dir", required=True, type=Path)
    wait_parser.add_argument("--target", required=True)
    wait_parser.add_argument("--looplab", default="looplab", help="LoopLab CLI executable")
    fit_parser = subs.add_parser("fit")
    fit_parser.add_argument("--experiment", type=Path, required=True)
    fit_parser.add_argument("--repo-root", type=Path)
    fit_parser.add_argument("--worker", type=Path)
    score_parser = subs.add_parser("score")
    score_parser.add_argument("model", type=Path)
    score_parser.add_argument("--trainer", choices=("walking", "navigation", "battle"), required=True)
    score_parser.add_argument("--worker", type=Path, required=True)
    score_parser.add_argument("--report", type=Path)
    score_parser.add_argument("--publish-replays", action="store_true")
    score_parser.add_argument("--base-ron", type=Path)
    score_parser.add_argument("--arena-seed", type=int)
    score_parser.add_argument("--arena-family", choices=("tanks10",))
    score_parser.add_argument("--variants", type=int, choices=range(1, 9), default=1)
    score_parser.add_argument("--threads", type=int, choices=range(1, 5), default=2)
    args = parser.parse_args()
    try:
        if args.command == "task":
            resolved = resolve_experiment(args)
            repo = args.repo.resolve()
            task = build_task(
                resolved,
                engine.load_catalog(),
                repo=repo,
                worker_root=args.worker_root,
                validation_seed=args.validation_seed,
                host_dir=materialize_host(repo, args.host_dir),
                score_only=args.score_only,
                freeze_inputs=True,
            )
            result, code = {"task": task, "experiment": portable_experiment(resolved)}, 0
            if args.out:
                write_json(args.out, result)
        elif args.command == "start":
            result, code = start(args)
            write_json(args.launch_report, result)
        elif args.command == "fit":
            result, code = fit(args, args.repo_root), 0
        elif args.command == "score":
            import ml_lab_host_score

            result, code = ml_lab_host_score.score(args), 0
        elif args.command == "wait":
            result, code = wait_for_looplab(args.run_dir, args.target, args.looplab)
        else:
            result = sidecar_action(args)
            code = 0 if result.get("ok") else 1
            if args.command == "stop":
                write_json(args.stop_report, result)
        print(json.dumps(result, ensure_ascii=False, allow_nan=False))
        return code
    except Exception as error:
        failure = {"status": "failed", "error": str(error)}
        report_path = getattr(args, "launch_report", None) or getattr(args, "stop_report", None)
        if report_path is not None:
            try:
                write_json(report_path, failure)
            except OSError:
                pass
        print(json.dumps(failure, ensure_ascii=False), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
