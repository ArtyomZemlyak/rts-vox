"""Label accepted target and route edits from the first observed weapon contact."""

import csv
import ctypes
import hashlib
import json
import math
import os
import subprocess
import sys
from collections import defaultdict
from ctypes import wintypes
from pathlib import Path
from statistics import mean

LAB = Path("D:/rts-vox-ml")
WORKER = LAB / "scoring/train_battle_adaptive_contact_v1.exe"
MODEL = LAB / "meta-packs/opponent-salvo-v18-f3066975.ron"
SCRIPTS = Path("C:/Users/artyo/Documents/rts-vox/scripts")
sys.path.insert(0, str(SCRIPTS))
from train_joint_actions import FEATURE_COUNT, FEATURE_SCALE, choose, fit

ASSETS = {"worker": WORKER, "stock": MODEL, "scorer": Path(__file__).resolve(),
          "trainer": SCRIPTS / "train_joint_actions.py", "moves": SCRIPTS / "train_contact_moves.py"}
FAMILIES = ("open", "crossing", "ridge", "shield", "spider")
OPPONENTS = ("rules", "v18")
ACTIONS = ("target", "route", "joint")
BASE = (3, 0, 0)
CASES = [(family, 20262501 + index + 5 * approach, deployment, (index + approach) % 2 == 0)
         for approach, deployment in enumerate(("close", "approach"))
         for index, family in enumerate(FAMILIES)]


def cpu_time(child):
    times = [wintypes.FILETIME() for _ in range(4)]
    query = ctypes.WinDLL("kernel32", use_last_error=True).GetProcessTimes
    query.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(wintypes.FILETIME)] * 4
    if not query(int(child._handle), *(ctypes.byref(t) for t in times)):
        raise ctypes.WinError(ctypes.get_last_error())
    return sum((t.dwHighDateTime << 32) + t.dwLowDateTime for t in times[2:]) / 10_000_000


def run_worker(command, name, *, threads=1):
    observed_cpu = 0.0
    with subprocess.Popen(command, env={**os.environ, "RTS_ML_THREADS": str(threads)}, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          creationflags=subprocess.CREATE_NO_WINDOW) as child:
        for _ in range(20):
            try:
                stdout, stderr = child.communicate(timeout=45)
                break
            except subprocess.TimeoutExpired:
                cpu = cpu_time(child)
                if child.poll() is None and cpu > observed_cpu:
                    print(f"{name} pid={child.pid} cpu_seconds={cpu:.2f}", flush=True)
                    observed_cpu = cpu
        else:
            child.kill()
            child.communicate()
            raise TimeoutError(f"{name} exceeded 900 seconds")
        if child.returncode or not stdout.startswith("ADAPTIVE_CONTACT 2 "):
            raise RuntimeError(f"{name}: {child.returncode}: {stdout[-400:]} {stderr[-800:]}")
        return stdout, cpu_time(child)


def load_trials(path, expected_arena):
    groups = defaultdict(dict)
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            side = row["side"]
            tick = int(row["tick"])
            key = tuple(json.loads(row["action"]))
            inputs = json.loads(row["features"])
            win, score = int(row["win"]), float(row["score"])
            assert row["arena"] == expected_arena and side in ("Allied", "Enemy")
            assert len(key) == 3 and all(type(value) is int for value in key)
            assert key not in groups[side] and (key == BASE or key[0] in range(len(ACTIONS)))
            assert len(inputs) == FEATURE_COUNT and all(type(value) is int and abs(value) <= FEATURE_SCALE for value in inputs)
            assert win in (-1, 0, 1) and math.isfinite(score)
            groups[side][key] = (tick, win, score, inputs)
    assert set(groups) == {"Allied", "Enemy"}
    for rows in groups.values():
        assert BASE in rows and {row[0] for row in rows.values()} == {rows[BASE][0]}
    return groups


def evaluate(case, opponent):
    family, seed, deployment, mixed = case
    name = f"{family}-{seed}-{deployment}-{opponent}"
    path = Path(f"contact-{name}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(MODEL), str(path), str(seed), "1",
               deployment, "--family", family]
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = run_worker(command, name)
    count = int(stdout.strip().removeprefix("ADAPTIVE_CONTACT 2 "))
    prefix = "approach" if deployment == "approach" else "generated"
    groups = load_trials(path, f"{prefix}_{family}_{seed}_00")
    assert sum(map(len, groups.values())) == count
    print(f"Completed {name} rows={count} cpu_seconds={cpu:.2f}", flush=True)
    return groups, cpu


def label_case(case, opponent):
    family, seed, deployment, mixed = case
    groups, cpu = evaluate(case, opponent)
    report = []
    options = {}
    for side, rows in groups.items():
        tick, base, base_score, _ = rows[BASE]
        best = [max((row[1] for key, row in rows.items() if key[0] == group), default=base)
                for group in range(len(ACTIONS))]
        counts = [sum(key[0] == group for key in rows) for group in range(len(ACTIONS))]
        report.append(dict(side=side, tick=tick, base=base, best=best, counts=counts))
        options[side] = {key: (inputs, (win - base) / 2, math.tanh((score - base_score) / 400))
                         for key, (_, win, score, inputs) in rows.items() if key != BASE}
    result = dict(family=family, seed=seed, deployment=deployment, mixed=mixed,
                  opponent=opponent, states=report, cpu_seconds=cpu)
    Path(f"result-{family}-{seed}-{opponent}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    return result, options


def cross_validate(states, labels):
    evaluated = []
    for family in FAMILIES:
        train = {key: choices for key, choices in states.items() if key[0] != family and choices}
        weights = fit(train, regularization=.75) if train else [0] * FEATURE_COUNT
        for key, options in states.items():
            if key[0] == family:
                action = choose(options, weights)
                gain = options[action][1] if action is not None else 0.0
                evaluated.append(dict(family=family, seed=key[1], opponent=key[2], side=key[3],
                                      action=action, gain=gain, points=labels[key] + gain))
    return evaluated


def main():
    os.environ.update(OPENBLAS_NUM_THREADS="1", OMP_NUM_THREADS="1", MKL_NUM_THREADS="1")
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    cases = []
    states = {}
    labels = {}
    for case in CASES:
        for opponent in OPPONENTS:
            result, options = label_case(case, opponent)
            cases.append(result)
            for side, choices in options.items():
                key = case[0], case[1], opponent, side
                states[key] = choices
                labels[key] = (next(row["base"] for row in result["states"] if row["side"] == side) + 1) / 2
    rows = [row for case in cases for row in case["states"]]
    predictions = cross_validate(states, labels)
    report = dict(states=len(rows), eligible=sum(bool(choices) for choices in states.values()),
                  alternatives=sum(len(choices) for choices in states.values()),
                  base_points=mean(labels.values()),
                  ceiling=mean((max(row["base"], *row["best"]) + 1) / 2 for row in rows),
                  model_points=mean(row["points"] for row in predictions),
                  model_gains=sum(row["gain"] > 0 for row in predictions),
                  model_losses=sum(row["gain"] < 0 for row in predictions))
    Path("contact-index.json").write_text(json.dumps(dict(**report, cases=cases, predictions=predictions), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
