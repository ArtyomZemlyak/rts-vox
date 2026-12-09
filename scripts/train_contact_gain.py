#!/usr/bin/env python3
"""Fit the runtime contact scorer on matched native battles and publish a lab run."""

import argparse
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor, as_completed
import csv
from dataclasses import dataclass
from datetime import datetime, timezone
from decimal import Decimal
from itertools import product
import json
import math
import os
from pathlib import Path
import platform
import shutil
import subprocess
from time import perf_counter
from statistics import median

import numpy as np

from export_contact_gain import COEFFICIENTS, SCALE, export_gain
import ml_lab_events as lab
from train_battle_meta_rl import supervised_worker
from watch_contact_gain import ROOT, SIDES, sha256, verify_arenas


FAMILIES = ("ridge", "shield", "open", "crossing", "spider", "tanks10")
STARTS = ("close", "approach")
CHECKPOINTS = "40,80,160,240,1000"
CONTINUE = (3, 0, 0)
PENALTIES = (4.0, 1.0, 0.25)
CUTOFFS = (0, 20_000, 50_000, 100_000)


@dataclass(frozen=True)
class Alternative:
    action: tuple
    win: int
    target: float
    short: tuple
    long: tuple
    armed: int


@dataclass(frozen=True)
class Encounter:
    seed: int
    win: int
    alternatives: tuple


def save_json(path, value):
    with path.open("x", encoding="utf-8") as file:
        json.dump(value, file, ensure_ascii=False, indent=2, allow_nan=False)
        file.write("\n")


def gain_inputs(branch, control):
    delta = [a - b for a, b in zip(branch, control, strict=True)]
    score = round(branch[7] * SCALE) - round(control[7] * SCALE)
    values = (delta[0] * (SCALE // 2),
              (delta[1] - delta[2]) * (SCALE // 8),
              (delta[3] - delta[4]) * (SCALE // 8),
              round(branch[5] * SCALE) - round(control[5] * SCALE),
              round(branch[6] * SCALE) - round(control[6] * SCALE),
              (abs(score) // 750) * (-1 if score < 0 else 1))
    return tuple(int(max(-SCALE, min(SCALE, value))) for value in values)


def read_encounters(path, seed, family, start):
    prefix = "generated" if start == "close" else "approach"
    arena = f"{prefix}_{family}_{seed}_00"
    grouped = defaultdict(dict)
    with path.open(newline="", encoding="utf-8") as stream:
        for row in csv.DictReader(stream, delimiter="\t"):
            branches = grouped[row["side"]]
            action = tuple(json.loads(row["action"]))
            trace = json.loads(row["trajectory"], parse_float=Decimal)
            if (row["arena"] != arena or action in branches or len(trace) != 5
                    or any(len(point) != 8 for point in trace)
                    or (trace[-1][0], trace[-1][7]) != (int(row["win"]), Decimal(row["score"]))):
                raise ValueError(f"Invalid native contact trace in {path.name}")
            branches[action] = int(row["tick"]), trace
    if set(grouped) != SIDES.keys():
        raise ValueError(f"Expected both sides in {path.name}")
    result = []
    for side in SIDES:
        branches = grouped[side]
        tick, control = branches.pop(CONTINUE)
        if len(branches) > 2:
            raise ValueError(f"Expected up to two ranked alternatives in {path.name}")
        base_win, *_, base_score = control[-1]
        alternatives = []
        for action, (decision, trial) in sorted(branches.items()):
            if decision != tick or tick < 0:
                raise ValueError(f"Unmatched decision in {path.name}")
            win, *_, score = trial[-1]
            target = (win - base_win) / 2 + 0.08 * math.tanh(float((score - base_score) / 400))
            first = gain_inputs(trial[0], control[0]) + gain_inputs(trial[1], control[1])
            alternatives.append(Alternative(action, win, target, first + gain_inputs(trial[2], control[2]),
                                            first + gain_inputs(trial[3], control[3]), min(trial[2][3:5])))
        result.append(Encounter(seed, base_win, tuple(alternatives)))
    return result


def previous_labels(source, pack):
    manifest = json.loads((source / "run.json").read_text(encoding="utf-8"))
    if (manifest["parameters"].get("algorithm") != "supervised-contact-gain"
            or manifest["base_sha256"] != sha256(pack)):
        raise ValueError("Reused labels need a contact training run with the same base pack")
    samples = {}
    for row in json.loads((source / "labels.json").read_text(encoding="utf-8")):
        seed, family, start = case = row["seed"], row["family"], row["start"]
        if (case in samples or type(seed) is not int or seed not in manifest["parameters"]["fit_seeds"]
                or family not in FAMILIES or start not in STARTS
                or row["table"] != f"{seed}-{family}-{start}.tsv"):
            raise ValueError("Invalid case in reused contact labels")
        samples[case] = source / "labels" / row["table"], row["sha256"]
    return samples


def collect(args, directory, pack, cases, reused):
    data = directory / "labels"
    data.mkdir()
    all_cases = sorted((*cases, *reused))
    label = "Сбор примеров из боёв · два приказа и продолжение"
    if reused:
        label = f"Сбор примеров из боёв · {len(reused)} арен из прошлого прогона"
    lab.stage("oracle", label, len(all_cases), directory=directory)

    def run_case(case):
        if (directory / "stop.request").exists():
            raise KeyboardInterrupt
        seed, family, start = case
        path = data / f"{seed}-{family}-{start}.tsv"
        command = [args.worker, "--probe-adaptive-contact", pack, path, str(seed), "1", start,
                   "--family", family, "--mixed-armies", "--after-first-shot", "--expanded-menu",
                   "--preview-limit=2", f"--preview-checkpoints={CHECKPOINTS}"]
        log_path = path.with_suffix(".log")
        with log_path.open("wb") as log:
            with supervised_worker(command, {**os.environ, "RTS_ML_THREADS": "1"}, directory, cwd=ROOT,
                                   stdout=log, stderr=subprocess.STDOUT,
                                   creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0)) as process:
                code = process.wait(timeout=180)
        if code:
            raise RuntimeError(f"Contact labels failed; see {log_path}")
        return case, path, read_encounters(path, *case)

    collected = {}
    samples = 0
    for case, (source, checksum) in reused.items():
        if (directory / "stop.request").exists():
            raise KeyboardInterrupt
        path = data / source.name
        shutil.copyfile(source, path)
        if sha256(path) != checksum:
            raise ValueError(f"Digest mismatch in reused contact labels: {source}")
        encounters = read_encounters(path, *case)
        collected[case] = path, encounters
        samples += sum(len(encounter.alternatives) for encounter in encounters)
    if reused:
        lab.metrics("oracle", len(collected), directory=directory, samples=samples)
    pool = ThreadPoolExecutor(max_workers=2)
    try:
        for future in as_completed(pool.submit(run_case, case) for case in cases):
            case, path, encounters = future.result()
            collected[case] = path, encounters
            samples += sum(len(encounter.alternatives) for encounter in encounters)
            lab.metrics("oracle", len(collected), directory=directory, samples=samples)
    finally:
        pool.shutdown(cancel_futures=True)
    save_json(directory / "labels.json", [
        dict(seed=seed, family=family, start=start, table=collected[seed, family, start][0].name,
             sha256=sha256(collected[seed, family, start][0]))
        for seed, family, start in all_cases
    ])
    return [encounter for case in all_cases for encounter in collected[case][1]]


def training_matrix(encounters):
    rows, values, masses = [], [], []
    for encounter in encounters:
        alternatives = encounter.alternatives
        if not alternatives:
            continue
        for window in ("short", "long"):
            for candidate in alternatives:
                rows.append(getattr(candidate, window))
                values.append(candidate.target)
                masses.append(0.5 / len(alternatives))
            if len(alternatives) == 2:
                a, b = alternatives
                rows.append([x - y for x, y in zip(getattr(a, window), getattr(b, window), strict=True)])
                values.append(a.target - b.target)
                masses.append(0.5)
    if not rows:
        raise ValueError("No accepted training alternatives")
    root_mass = np.sqrt(np.asarray(masses))
    features = np.asarray(rows, dtype=np.float64) / SCALE
    return features * root_mass[:, None], np.asarray(values) * root_mass


def fit_cpu(x, y, prior, strength):
    return np.linalg.solve(x.T @ x + strength * np.eye(COEFFICIENTS), x.T @ y + strength * prior)


def quantize(weights):
    return tuple(int(value) for value in np.rint(np.clip(weights, -1, 1) * SCALE))


def fit_backend(matrix, prior, compare_gpu):
    if not compare_gpu:
        return fit_cpu, {"selected": "cpu"}
    try:
        import torch
    except ImportError:
        return fit_cpu, {"selected": "cpu", "cuda": "PyTorch unavailable"}
    if not torch.cuda.is_available():
        return fit_cpu, {"selected": "cpu", "cuda": "CUDA unavailable"}

    def fit_gpu(x, y, prior, strength):
        x, y, center = [torch.as_tensor(value, dtype=torch.float64, device="cuda") for value in (x, y, prior)]
        identity = torch.eye(COEFFICIENTS, dtype=torch.float64, device="cuda")
        return torch.linalg.solve(x.T @ x + strength * identity, x.T @ y + strength * center).cpu().numpy()

    def benchmark(fit):
        value = fit(*matrix, prior, 1.0)
        times = []
        for _ in range(7):
            start = perf_counter()
            fit(*matrix, prior, 1.0)
            times.append(perf_counter() - start)
        return value, median(times)

    cpu, cpu_seconds = benchmark(fit_cpu)
    try:
        gpu, gpu_seconds = benchmark(fit_gpu)
    except RuntimeError as error:
        return fit_cpu, {"selected": "cpu", "cpu_seconds": cpu_seconds, "cuda": str(error)}
    same = quantize(cpu) == quantize(gpu)
    use_gpu = same and gpu_seconds < cpu_seconds
    return (fit_gpu if use_gpu else fit_cpu), dict(
        selected="cuda" if use_gpu else "cpu", cpu_seconds=cpu_seconds,
        cuda_seconds=gpu_seconds, quantized_equal=same, gpu=torch.cuda.get_device_name(0))


def outcome(encounter, weights, cutoff):
    bound = cutoff * SCALE

    def estimates(window):
        return sorted(
            [(bound, CONTINUE, encounter.win)] +
            [(sum(x * w for x, w in zip(getattr(option, window), weights, strict=True)), option.action, option.win)
             for option in encounter.alternatives],
            key=lambda row: (-row[0], row[1] != CONTINUE, row[1]),
        )

    predictions = estimates("short")
    large = any(option.armed >= 6 for option in encounter.alternatives)
    close = (len(predictions) > 1 and predictions[0][0] - predictions[1][0] <= SCALE * SCALE // 50)
    if large or close and any(option.armed > 0 for option in encounter.alternatives):
        predictions = estimates("long")
    return predictions[0][2]


def fit(args, directory, encounters, prior_coefficients):
    prior = np.asarray(prior_coefficients[1:]) / SCALE
    full = training_matrix(encounters)
    solve, timing = fit_backend(full, prior, args.benchmark_cuda)
    folds = []
    for seed in sorted({encounter.seed for encounter in encounters}):
        validation = [encounter for encounter in encounters if encounter.seed == seed]
        folds.append((training_matrix([encounter for encounter in encounters if encounter.seed != seed]),
                      training_matrix(validation), validation,
                      [outcome(encounter, prior_coefficients[1:], prior_coefficients[0]) for encounter in validation]))
    lab.stage("target_pairs", "Обучение оценки приказов · проверка по наборам карт",
              len(PENALTIES), directory=directory)
    report = []
    selected = None
    for step, strength in enumerate(PENALTIES, 1):
        if (directory / "stop.request").exists():
            raise KeyboardInterrupt
        models = [quantize(solve(*train, prior, strength)) for train, _, _, _ in folds]
        losses = [float(np.mean((x @ (np.asarray(model) / SCALE) - y) ** 2))
                  for (_, (x, y), _, _), model in zip(folds, models, strict=True)]
        loss = float(np.mean(losses))
        best_points = 0.0
        for cutoff in CUTOFFS:
            wins = [[outcome(encounter, model, cutoff) for encounter in validation]
                    for (_, _, validation, _), model in zip(folds, models, strict=True)]
            paired = [win - before for (_, _, _, baseline), observed in zip(folds, wins, strict=True)
                      for win, before in zip(observed, baseline, strict=True)]
            bank_delta = [sum(observed) - sum(baseline)
                          for (_, _, _, baseline), observed in zip(folds, wins, strict=True)]
            points = (sum(sum(bank) for bank in wins) + len(encounters)) / (2 * len(encounters))
            priority = (min(bank_delta), sum(paired), -sum(change < 0 for change in paired), -loss)
            if selected is None or priority > selected[0]:
                selected = priority, strength, cutoff
            report.append(dict(strength=strength, cutoff=cutoff / SCALE, points=points,
                               relative_points=sum(paired) / (2 * len(encounters)), bank_delta=bank_delta,
                               better=sum(change > 0 for change in paired), worse=sum(change < 0 for change in paired),
                               validation_loss=loss))
            best_points = max(points, best_points)
        lab.metrics("target_pairs", step, directory=directory, loss=loss, holdout=best_points)
    _, strength, cutoff = selected
    learned = quantize(solve(*full, prior, strength))
    policy_path = directory / "trained-contact-gain.json"
    save_json(policy_path, dict(forecast=[weight / SCALE for weight in learned], cutoff=cutoff / SCALE))
    weights = directory / "forecast-gain.txt"
    export_gain(policy_path, weights)
    prior_points = (sum(sum(baseline) for _, _, _, baseline in folds) + len(encounters)) / (2 * len(encounters))
    save_json(directory / "fit-report.json", dict(
        prior_points=prior_points, strength=strength, cutoff=cutoff / SCALE,
        cases=len(encounters), candidates=len(report), backend=timing, validation=report))
    for path, label in ((weights, "Обученные веса оценки приказа"), (directory / "fit-report.json", "Отчёт подбора весов")):
        lab.emit("artifact", directory=directory, path=path.name, label=label, stage="target_pairs",
                 step=len(PENALTIES), kind="report")
    return weights


def seed_value(value):
    value = int(value)
    if not 0 <= value < 2**64:
        raise argparse.ArgumentTypeError("Seed must be an unsigned 64-bit integer")
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("worker", "pack", "prior", "run-dir"):
        parser.add_argument(f"--{option}", type=Path, required=True)
    parser.add_argument("--fit-seed", type=seed_value, action="append", default=[])
    parser.add_argument("--fit-family", choices=FAMILIES, action="append")
    parser.add_argument("--reuse-labels", type=Path)
    parser.add_argument("--watch-seed", type=seed_value, action="append", default=[])
    parser.add_argument("--benchmark-cuda", action="store_true")
    args = parser.parse_args()
    for key in ("worker", "pack", "prior"):
        path = getattr(args, key).resolve()
        if not path.is_file():
            parser.error(f"File does not exist: {path}")
        setattr(args, key, path)
    if len(set(args.fit_seed)) != len(args.fit_seed):
        parser.error("Fit seeds must be distinct")
    families = args.fit_family or FAMILIES
    if len(set(families)) != len(families):
        parser.error("Fit families must be distinct")
    cases = list(product(sorted(args.fit_seed), families, STARTS))
    reused = previous_labels(args.reuse_labels.resolve(), args.pack) if args.reuse_labels else {}
    if set(cases) & reused.keys():
        parser.error("New and reused label cases must not overlap")
    fit_seeds = sorted({seed for seed, _, _ in (*cases, *reused)})
    if len(fit_seeds) < 3:
        parser.error("Use at least three distinct seeds to fit and cross-check by seed")
    if len(set(args.watch_seed)) != len(args.watch_seed) or set(args.watch_seed) & set(fit_seeds):
        parser.error("Watch seeds must be distinct and separate from the training seeds")
    prior = tuple(map(int, args.prior.read_text(encoding="ascii").strip().split(",")))
    if len(prior) != COEFFICIENTS + 1 or prior[0] < 0 or any(abs(weight) > SCALE for weight in prior):
        parser.error("Expected a bounded contact-gain cutoff and 18 coefficients")
    directory = args.run_dir.resolve()
    directory.mkdir(parents=True)
    try:
        pack, prior_path = directory / "base.ron", directory / "prior-gain.txt"
        shutil.copyfile(args.pack, pack)
        shutil.copyfile(args.prior, prior_path)
        save_json(directory / "run.json", dict(
            schema=1, id=directory.name, trainer="battle", profile="contact-check",
            seed=fit_seeds[0], threads=2, python=platform.python_version(),
            started_at=datetime.now(timezone.utc).isoformat(),
            worker_sha256=sha256(args.worker), base_sha256=sha256(pack),
            parameters=dict(algorithm="supervised-contact-gain", fit_seeds=fit_seeds,
                            watch_seeds=sorted(args.watch_seed), prior_sha256=sha256(prior_path),
                            forecast_ticks=160, forecast_extension=240, reused_arenas=len(reused))))
        encounters = collect(args, directory, pack, cases, reused)
        weights = fit(args, directory, encounters, prior)
        if args.watch_seed:
            args.forecast_ticks, args.extend_forecast, args.side = 160, True, "Allied"
            args.arena = list(product(sorted(args.watch_seed), ("ridge", "tanks10"), ("approach",)))
            verify_arenas(args, directory, pack, weights)
        lab.terminal("complete", "Обучение оценки приказов завершено", directory=directory)
    except KeyboardInterrupt:
        lab.terminal("cancelled", "Обучение остановлено", directory=directory)
        return 130
    except Exception as error:
        lab.terminal("failed", str(error), directory=directory)
        raise
    print(directory, flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
