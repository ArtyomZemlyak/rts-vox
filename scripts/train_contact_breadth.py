#!/usr/bin/env python3
"""Fit and verify a two-or-four forecast budget in native RTS Vox battles."""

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

from battle_tactics_policy import ARENA_TITLES
import ml_lab_events as lab
from train_battle_meta_rl import supervised_worker
from watch_contact_gain import DEPLOYMENTS, ROOT, SIDES, STAGE, sha256, stream_contact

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


def simulate(args, directory, pack, gain, weights, split, seed, family, start, role=None, *, ordinal=None):
    batched = role is None
    roles = (ROLES if weights is not None else ("two", "four")) if batched else (role,)
    path = directory / "matches" / f"{split}-{seed}-{family}-{start}-{role or 'batch'}.tsv"
    limit = 2 if role == "two" else 4
    if batched:
        gate = ["--forecast-breadth-batch"]
        if weights is not None:
            gate.append(f"--forecast-learned-breadth={weights}")
    elif role == "model":
        gate = [f"--forecast-learned-breadth={weights}"]
    elif role == "confidence":
        gate = ["--forecast-confidence-breadth"]
    else:
        gate = ["--forecast-breadth-trace"]
    cmd = [args.worker, "--probe-adaptive-contact", pack, path, str(seed), "1", start, "--family", family,
           "--mixed-armies", "--after-first-shot", "--expanded-menu", f"--forecast-ticks={HORIZON}",
           f"--forecast-limit={limit}", f"--forecast-learned-gain={gain}", "--forecast-stats", *gate]
    if ordinal is not None:
        watch_side = "Allied"
        tape = directory / "battle-attempts" / f"attempt-{ordinal:08}.rtsr"
        title = "Танки 10×10" if family == "tanks10" else ARENA_TITLES[family]
        label = f"{title} · {DEPLOYMENTS[start]} · {SIDES[watch_side]} · Модель"
        cmd += [f"--forecast-watch={tape}", f"--forecast-watch-side={watch_side}"]
        sealed, _ = stream_contact(cmd, directory, tape, watch_side, label, ordinal,
                                   path.with_suffix(".log"), timeout=180)
    else:
        with path.with_suffix(".log").open("wb") as stream:
            with supervised_worker(cmd, {**os.environ, "RTS_ML_THREADS": "1"}, directory, cwd=ROOT, stdout=stream,
                                   stderr=stream) as worker:
                if worker.wait(timeout=180):
                    raise RuntimeError(f"Native forecast failed for {path.name}")
    base = "generated" if start == "close" else "approach"
    arena = f"{base}_{family}_{seed}_00"
    matches = {mode: {} for mode in roles}
    shared = {}
    with path.open(encoding="utf-8", newline="") as stream:
        for row in csv.DictReader(stream, delimiter="\t"):
            side = row["side"]
            mode = row["forecast_mode"] if batched else role
            values = json.loads(row["forecast_work"])
            inputs = json.loads(row["forecast_breadth"])
            outcome = int(row["win"])
            if (row["arena"] != arena or side not in SIDES or mode not in matches or side in matches[mode]
                    or outcome not in (-1, 0, 1)
                    or len(values) != 5 or any(not isinstance(value, int) or value < 0 for value in values)
                    or values[4] > (2 if mode == "two" else 4) or (inputs is None) != (values[4] < 2)
                    or (inputs is not None and (len(inputs) != WIDTH or inputs[0] != SCALE
                       or any(not isinstance(value, int) or abs(value) > SCALE for value in inputs)))):
                raise ValueError(f"Invalid native call in {path.name}")
            matches[mode][side] = dict(arena=arena, decision_tick=int(row["tick"]), action=json.loads(row["action"]),
                                       outcome=outcome, score=float(row["score"]), ticks=sum(values[:3]),
                                       branches=values[4], inputs=inputs)
            if batched:
                work = json.loads(row["forecast_batch_work"])
                if (len(work) != 2 or any(type(value) is not int or value < 0 for value in work)
                        or shared.setdefault(side, work) != work):
                    raise ValueError(f"Inconsistent shared forecast work in {path.name}")
    if any(results.keys() != SIDES.keys() for results in matches.values()):
        raise ValueError(f"Both sides are required for every mode in {path.name}")
    if ordinal is not None:
        model = matches["model"][watch_side]
        if sealed is not None:
            _, action, choice = sealed
            if model["decision_tick"] < 0 or action != model["action"]:
                raise ValueError(f"The recording disagrees with the verified order in {path.name}")
            lab.attempt(tape, label, STAGE, 0, "battle-attempt", ordinal=ordinal,
                        directory=directory, candidate="candidate", side=watch_side, arena=arena,
                        split="HOLDOUT_UNSEEN", score=model["score"], outcome=model["outcome"],
                        opening_choice=choice)
        elif model["decision_tick"] >= 0:
            raise RuntimeError(f"The verified fight did not finish its recording in {path.name}")
    return matches, shared


def table(args, directory, pack, gain, weights, split, task, *, ordinal=None):
    seed, family, start = task
    roles = ROLES if weights is not None else ("two", "four")
    if args.separate_forecasts:
        trials = {role: simulate(args, directory, pack, gain, weights, split, seed, family, start, role)[0][role]
                  for role in roles}
        shared = {}
    else:
        trials, shared = simulate(args, directory, pack, gain, weights, split, seed, family, start, ordinal=ordinal)
    pairs = []
    for side in SIDES:
        row = dict(seed=seed, family=family, start=start, side=side, **{role: trials[role][side] for role in roles})
        base = row["two"]
        if any((row[role]["inputs"], row[role]["decision_tick"]) != (base["inputs"], base["decision_tick"])
               for role in roles):
            raise ValueError("The forecasts disagree before the first two alternatives")
        if row["four"]["ticks"] < base["ticks"]:
            raise ValueError("Four alternatives used less work than the same two")
        if side in shared:
            if shared[side][0] != row["four"]["ticks"]:
                raise ValueError("Shared forecast work differs from examining all four variants")
            row["shared_work"] = shared[side]
        pairs.append(row)
    return pairs


def collect(args, directory, pack, gain, weights, split, seeds, *, watch=False, progress=None):
    stage = "oracle" if split == "train" else STAGE
    task_list = [(seed, family, start) for seed in seeds for family in args.family for start in STARTS]
    featured = {(seeds[0], family, "approach") for family in args.family} if watch else set()
    records = []
    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        def cases():
            for ordinal, task in enumerate((task for task in task_list if task in featured), 1):
                yield table(args, directory, pack, gain, weights, split, task, ordinal=ordinal)
            remaining = (task for task in task_list if task not in featured)
            yield from pool.map(lambda task: table(args, directory, pack, gain, weights, split, task), remaining)

        for result in cases():
            records.extend(result)
            if progress is not None:
                progress(len(result))
            if weights is None:
                samples = sum(row["two"]["inputs"] is not None for row in records)
                lab.metrics(stage, len(records), directory=directory, samples=samples)
                continue
            for matched in result:
                for role, name in (("two", "stock"), ("model", "candidate"), ("four", "wide"),
                                   ("confidence", "confidence")):
                    case = matched[role]
                    lab.emit("match", directory=directory, stage=stage, step=0, id=name, arena=case["arena"],
                             side=matched["side"], opponent="Rules", split="HOLDOUT_UNSEEN",
                             outcome=case["outcome"], score=case["score"],
                             forecast=dict(ticks=case["ticks"], branches=case["branches"]))
            model = summarize(records, "model")
            base = summarize(records, "two")
            lab.metrics(stage, len(records), directory=directory, baseline=base["point_rate"],
                        holdout_win_rate=model["point_rate"],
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


def work_totals(records, roles):
    if "shared_work" not in records[0]:
        return None
    return dict(preview_ticks=sum(row["shared_work"][0] for row in records),
                completion_ticks=sum(row["shared_work"][1] for row in records),
                separate_preview_ticks=sum(row[role]["ticks"] for row in records for role in roles))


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


def run(args, looplab=None):
    directory = args.run_dir.resolve()
    directory.mkdir(parents=True)
    if looplab is not None:
        save(directory / "looplab.json", looplab)
    (directory / "matches").mkdir()
    watch = not args.separate_forecasts
    if watch:
        (directory / "battle-attempts").mkdir()
    pack = directory / "base.ron"
    gain = directory / "forecast-gain.txt"
    shutil.copyfile(args.pack, pack)
    shutil.copyfile(args.gain, gain)
    parameters = dict(algorithm="learned-contact-breadth", forecast_ticks=HORIZON,
                      train_seeds=args.train_seed, holdout_seeds=args.holdout_seed, tick_price=TICK_PRICE,
                      shared_forecasts=not args.separate_forecasts, arena_families=args.family,
                      watch_seeds=args.holdout_seed[:1] if watch else [])
    save(directory / "run.json", dict(schema=1, id=directory.name, trainer="battle", profile="quick",
         seed=args.train_seed[0], threads=args.workers, python=platform.python_version(),
         started_at=datetime.now(timezone.utc).isoformat(), worker_sha256=sha256(args.worker),
         base_sha256=sha256(pack), parameters=parameters))
    started = perf_counter()
    try:
        training_title = ("Сравниваем два и четыре варианта на учебных аренах" if args.separate_forecasts else
                          "Собираем примеры для двух бюджетов за один расчёт")
        lab.stage("oracle", training_title,
                  4 * len(args.train_seed) * len(args.family), directory=directory, preview="disabled")
        training = collect(args, directory, pack, gain, None, "train", args.train_seed)
        lab.stage("target_pairs", "Обучаем модель выбирать число вариантов", directory=directory, preview="disabled")
        weights, candidates = train(training)
        model = directory / "forecast-breadth.txt"
        model.write_text(",".join(map(str, weights)) + "\n", encoding="ascii")
        frozen = sha256(model)
        save(directory / "training.json", dict(rows=training, validation=candidates, weights_sha256=frozen,
                                               shared_work=work_totals(training, ("two", "four"))))
        lab.emit("artifact", directory=directory, stage="target_pairs", step=0, path=model.name,
                 label="Веса выбора числа вариантов", kind="checkpoint")
        verification_title = ("Проверяем выбор между двумя и четырьмя вариантами на новых аренах"
                              if args.separate_forecasts else "Сравниваем четыре режима общим расчётом на новых аренах")
        lab.stage(STAGE, verification_title,
                  4 * len(args.holdout_seed) * len(args.family), directory=directory, preview="live" if watch else "reports")
        holdout = collect(args, directory, pack, gain, model, "holdout", args.holdout_seed, watch=watch)
        if sha256(model) != frozen:
            raise RuntimeError("The frozen model changed during verification")
        by_family = {}
        for family in args.family:
            matches = [row for row in holdout if row["family"] == family]
            by_family[family] = {role: summarize(matches, role) for role in ROLES}
        report = dict(metrics={role: summarize(holdout, role) for role in ROLES}, by_family=by_family, model_sha256=frozen,
                      widened=verify(holdout, weights), matches=len(holdout), rows=holdout,
                      shared_work=work_totals(holdout, ROLES), seconds=round(perf_counter()-started, 3))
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
    parser.add_argument("--family", choices=ARENA_TITLES, action="append", help="Arena family, defaults to tanks10")
    parser.add_argument("--workers", type=int, choices=range(1, 5), default=2)
    parser.add_argument("--separate-forecasts", action="store_true", help="Run each budget in its own worker invocation")
    parser.add_argument("--looplab-fit", action="store_true", help="Publish this node attempt to the F9 campaign viewer")
    args = parser.parse_args()
    all_seeds = [*args.train_seed, *args.holdout_seed]
    if len(args.train_seed) < 2 or len(set(all_seeds)) != len(all_seeds) or not all(0 <= seed < 2**64 for seed in all_seeds):
        parser.error("Use at least two training seeds and distinct unsigned seeds in both sets")
    args.family = list(dict.fromkeys(args.family or ("tanks10",)))
    args.worker = args.worker.resolve(strict=True)
    metadata = None
    if args.looplab_fit:
        from ml_lab_looplab import fit_metadata, prepare_fit_directory

        workspace = Path.cwd().resolve()
        directory = workspace / "ml-run"
        metadata = fit_metadata(workspace)
        if args.run_dir.absolute() != directory or "attempt" not in metadata:
            parser.error("--looplab-fit requires an active LoopLab node attempt and --run-dir ml-run")
        prepare_fit_directory(directory, metadata)
    run(args, metadata)


if __name__ == "__main__":
    main()
