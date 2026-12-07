#!/usr/bin/env python3
"""Fit and verify a two-or-four forecast budget in native 10×10 RTS Vox battles."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import csv
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import platform
import shutil
from time import perf_counter

import numpy as np

import ml_lab_events as lab
from train_battle_meta_rl import supervised_worker
from watch_contact_gain import ROOT, SIDES, sha256

SCALE = 1_000_000
HORIZON = 240
WIDTH = 7
ROLES = ("two", "four", "model", "confidence")
STARTS = ("close", "approach")
TICK_PRICE = 0.03 / 480


def save(path, data):
    with path.open("x", encoding="utf-8") as stream:
        json.dump(data, stream, ensure_ascii=False, indent=2, allow_nan=False)
        stream.write("\n")


def simulate(args, directory, pack, gain, weights, split, seed, start, role):
    path = directory / "matches" / f"{split}-{seed}-{start}-{role}.tsv"
    limit = 2 if role == "two" else 4
    gate = "--forecast-breadth-trace"
    if role == "model":
        gate = f"--forecast-learned-breadth={weights}"
    elif role == "confidence":
        gate = "--forecast-confidence-breadth"
    cmd = [args.worker, "--probe-adaptive-contact", pack, path, str(seed), "1", start, "--family", "tanks10",
           "--mixed-armies", "--after-first-shot", "--expanded-menu", f"--forecast-ticks={HORIZON}",
           f"--forecast-limit={limit}", f"--forecast-learned-gain={gain}", "--forecast-stats", gate]
    with path.with_suffix(".log").open("wb") as stream:
        with supervised_worker(cmd, {**os.environ, "RTS_ML_THREADS": "1"}, directory, cwd=ROOT, stdout=stream,
                               stderr=stream) as worker:
            if worker.wait(timeout=180):
                raise RuntimeError(f"Native forecast failed for {path.name}")
    base = "generated" if start == "close" else "approach"
    arena = f"{base}_tanks10_{seed}_00"
    matches = {}
    with path.open(encoding="utf-8", newline="") as stream:
        for row in csv.DictReader(stream, delimiter="\t"):
            side = row["side"]
            values = json.loads(row["forecast_work"])
            inputs = json.loads(row["forecast_breadth"])
            outcome = int(row["win"])
            if (row["arena"] != arena or side not in SIDES or side in matches or outcome not in (-1, 0, 1)
                    or len(values) != 5 or any(not isinstance(value, int) or value < 0 for value in values)
                    or values[4] > limit or (inputs is None) != (values[4] < 2)
                    or (inputs is not None and (len(inputs) != WIDTH or inputs[0] != SCALE
                       or any(not isinstance(value, int) or abs(value) > SCALE for value in inputs)))):
                raise ValueError(f"Invalid native call in {path.name}")
            matches[side] = dict(arena=arena, decision_tick=int(row["tick"]), action=json.loads(row["action"]),
                                 outcome=outcome, score=float(row["score"]), ticks=sum(values[:3]),
                                 branches=values[4], inputs=inputs)
    if matches.keys() != SIDES.keys():
        raise ValueError(f"Both sides are required in {path.name}")
    return matches


def table(args, directory, pack, gain, weights, split, task):
    seed, start = task
    roles = ROLES if weights is not None else ("two", "four")
    trials = {role: simulate(args, directory, pack, gain, weights, split, seed, start, role) for role in roles}
    pairs = []
    for side in SIDES:
        row = dict(seed=seed, start=start, side=side, **{role: trials[role][side] for role in roles})
        base = row["two"]
        if any((row[role]["inputs"], row[role]["decision_tick"]) != (base["inputs"], base["decision_tick"])
               for role in roles):
            raise ValueError("The forecasts disagree before the first two alternatives")
        if row["four"]["ticks"] < base["ticks"]:
            raise ValueError("Four alternatives used less work than the same two")
        pairs.append(row)
    return pairs


def collect(args, directory, pack, gain, weights, split, seeds):
    stage = "oracle" if split == "train" else "seeded_verify"
    task_list = [(seed, start) for seed in seeds for start in STARTS]
    records = []
    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        tasks = pool.map(lambda task: table(args, directory, pack, gain, weights, split, task), task_list)
        for result in tasks:
            records.extend(result)
            if weights is None:
                lab.metrics(stage, len(records), directory=directory)
                continue
            for matched in result:
                for role, name in (("two", "stock"), ("model", "candidate"), ("four", "wide"),
                                   ("confidence", "confidence")):
                    case = matched[role]
                    lab.emit("match", directory=directory, stage=stage, step=0, id=name, arena=case["arena"],
                             side=matched["side"], opponent="Rules", split="HOLDOUT_UNSEEN",
                             outcome=case["outcome"], score=case["score"])
            model = summarize(records, "model")
            base = summarize(records, "two")
            lab.metrics(stage, len(records), directory=directory, baseline=base["point_rate"],
                        final_score=model["point_rate"], holdout_win_rate=model["point_rate"],
                        forecast_ticks=model["ticks"], baseline_forecast_ticks=base["ticks"])
    return records


def linear_fit(inputs, target, regularization):
    penalty = np.eye(inputs.shape[1]) * regularization
    penalty[0, 0] = 0
    return np.linalg.solve(inputs.T @ inputs + penalty, inputs.T @ target)


def train(records):
    examples = [row for row in records if row["two"]["inputs"] is not None]
    if not examples:
        return [0] * WIDTH, []
    x = np.asarray([row["two"]["inputs"] for row in examples], dtype=np.float64) / SCALE
    groups = np.array([row["seed"] for row in examples])
    ticks = np.array([row["four"]["ticks"] - row["two"]["ticks"] for row in examples])
    gain = np.array([(row["four"]["outcome"] - row["two"]["outcome"]) / 2 for row in examples])
    target = gain - TICK_PRICE * ticks
    if len(set(groups)) < 2:
        return [0] * WIDTH, []
    trials = []
    for penalty in (0.25, 1., 4.):
        prediction = np.empty(len(examples))
        for seed in sorted(set(groups)):
            heldout = groups == seed
            prediction[heldout] = x[heldout] @ linear_fit(x[~heldout], target[~heldout], penalty)
        for margin in (0., .03, .06, .12):
            select = prediction > margin
            trials.append(dict(penalty=penalty, margin=margin, expanded=int((select & (ticks > 0)).sum()),
                               net=float(target[select].sum()), gained=float(gain[select].sum()),
                               spent=int(ticks[select].sum())))
    best = max(trials, key=lambda row: (row["net"], row["gained"], -row["spent"]))
    if best["net"] <= 0:
        return [0] * WIDTH, trials
    weights = linear_fit(x, target, best["penalty"])
    weights[0] -= best["margin"]
    weights = np.rint(weights * (SCALE / max(1., np.max(np.abs(weights))))).astype(int).tolist()
    return weights, trials


def summarize(records, role):
    scores = [row[role]["outcome"] for row in records]
    return dict(wins=scores.count(1), draws=scores.count(0), losses=scores.count(-1),
                point_rate=(scores.count(1) + scores.count(0) / 2) / len(scores),
                ticks=sum(row[role]["ticks"] for row in records))


def verify(records, weights):
    widened = 0
    for row in records:
        inputs = row["two"]["inputs"]
        expand = inputs is not None and sum(x * w for x, w in zip(inputs, weights, strict=True)) > 0
        expected = row["four" if expand else "two"]
        if row["model"] != expected:
            raise ValueError("The native gate disagrees with the matched fixed-budget forecasts")
        close = False
        if inputs is not None and min(inputs[3:5]) > 0:
            _, runner_up, best = sorted((0, inputs[1], inputs[2]))
            close = best - runner_up <= SCALE // 50
        if row["confidence"] != row["four" if close else "two"]:
            raise ValueError("The native confidence rule disagrees with the matched fixed-budget forecasts")
        widened += row["model"]["branches"] > row["two"]["branches"]
    return widened


def run(args):
    directory = args.run_dir.resolve()
    directory.mkdir(parents=True)
    (directory / "matches").mkdir()
    pack = directory / "base.ron"
    gain = directory / "forecast-gain.txt"
    shutil.copyfile(args.pack, pack)
    shutil.copyfile(args.gain, gain)
    parameters = dict(algorithm="learned-contact-breadth", forecast_ticks=HORIZON,
                      train_seeds=args.train_seed, holdout_seeds=args.holdout_seed, tick_price=TICK_PRICE)
    save(directory / "run.json", dict(schema=1, id=directory.name, trainer="battle", profile="quick",
         seed=args.train_seed[0], threads=args.workers, python=platform.python_version(),
         started_at=datetime.now(timezone.utc).isoformat(), worker_sha256=sha256(args.worker),
         base_sha256=sha256(pack), parameters=parameters))
    started = perf_counter()
    try:
        lab.stage("oracle", "Сравниваем два и четыре варианта на учебных аренах",
                  4 * len(args.train_seed), directory=directory, preview="disabled")
        training = collect(args, directory, pack, gain, None, "train", args.train_seed)
        lab.stage("target_pairs", "Обучаем модель выбирать число вариантов", directory=directory, preview="disabled")
        weights, candidates = train(training)
        model = directory / "forecast-breadth.txt"
        model.write_text(",".join(map(str, weights)) + "\n", encoding="ascii")
        frozen = sha256(model)
        save(directory / "training.json", dict(rows=training, validation=candidates, weights_sha256=frozen))
        lab.emit("artifact", directory=directory, stage="target_pairs", step=0, path=model.name,
                 label="Веса выбора числа вариантов", kind="checkpoint")
        lab.stage("seeded_verify", "Проверяем выбор между двумя и четырьмя вариантами на новых аренах",
                  4 * len(args.holdout_seed), directory=directory, preview="reports")
        holdout = collect(args, directory, pack, gain, model, "holdout", args.holdout_seed)
        if sha256(model) != frozen:
            raise RuntimeError("The frozen model changed during verification")
        report = dict(metrics={role: summarize(holdout, role) for role in ROLES}, model_sha256=frozen,
                      widened=verify(holdout, weights), matches=len(holdout), rows=holdout,
                      seconds=round(perf_counter()-started, 3))
        save(directory / "verification.json", report)
        for name, title in (("training.json", "Учебные бои и отбор модели"),
                            ("verification.json", "Результаты и затраты прогноза")):
            lab.emit("artifact", directory=directory, stage="seeded_verify", step=0, path=name,
                     label=title, kind="report")
        lab.terminal("complete", "Проверка прогноза завершена", directory=directory)
        print(json.dumps({key: value for key, value in report.items() if key != "rows"}), flush=True)
    except KeyboardInterrupt:
        lab.terminal("cancelled", "Проверка прогноза остановлена", directory=directory)
        raise
    except Exception as error:
        lab.terminal("failed", str(error), directory=directory)
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("worker", "pack", "gain", "run-dir"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    parser.add_argument("--train-seed", type=int, action="append", required=True)
    parser.add_argument("--holdout-seed", type=int, action="append", required=True)
    parser.add_argument("--workers", type=int, choices=range(1, 5), default=2)
    args = parser.parse_args()
    all_seeds = [*args.train_seed, *args.holdout_seed]
    if len(args.train_seed) < 2 or len(set(all_seeds)) != len(all_seeds) or not all(0 <= seed < 2**64 for seed in all_seeds):
        parser.error("Use at least two training seeds and distinct unsigned seeds in both sets")
    args.worker = args.worker.resolve(strict=True)
    run(args)


if __name__ == "__main__":
    main()
