"""Fit RTS predictors of when a close early forecast merits a recheck."""

import json
import os
import sys
from collections import defaultdict
from importlib import import_module
from itertools import combinations
from pathlib import Path
from statistics import mean


if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np


sys.path.insert(0, str(Path(__file__).resolve().parent))
models = import_module("score-contact-telemetry-outcomes-v1")
corpus, forecast, paired = models.corpus, models.forecast, models.paired
ASSETS = {"scorer": Path(__file__).resolve(), "models": Path(models.__file__).resolve(),
          "corpus": Path(corpus.__file__).resolve(), "history": models.HISTORY, "fresh": models.FRESH,
          "conflicts": corpus.ASSETS["recent"], "ridge": corpus.ASSETS["ridge"]}
OUTPUT = "contact-near-tie-learning-index.json"
BASE = paired.BASE
MARGIN = forecast.trajectory.HEURISTIC_MARGIN
MODES = ("heuristic", "near-tie", "learned-switch", "learned-recheck")
KINDS = (0, 1, 2, 4)
SWITCH_MARGIN = .10
RECHECK_MARGIN = .025


def load(index, *, telemetry):
    cases = json.loads(index.read_bytes())["cases"]
    for case in cases:
        raw = index.parent / case["table"]
        assert paired.digest(raw) == case["sha256"]
        if telemetry:
            data, ticks = corpus.read(raw, tuple(case[field] for field in corpus.FIELDS), telemetry=True)
            assert ticks == case["ticks"]
            points = {side: {key: pair[1] for key, pair in rows.items()} for side, rows in data.items()}
            traces = {side: {key: pair[2] for key, pair in rows.items()} for side, rows in data.items()}
        else:
            data = paired.read_table(raw, case)
            points = {side: {key: (row.outcome + 1) / 2 for key, row in rows.items()} for side, rows in data.items()}
            traces = {side: {key: row.trajectory for key, row in rows.items()} for side, rows in data.items()}
        for side in points:
            yield dict(seed=case["seed"], family=case["family"], deployment=case["deployment"], opponent=case["opponent"],
                       mixed=case["mixed"], side=side, points=points[side], traces=traces[side],
                       slates=case["slates"][side] if telemetry else {})


def candidate(row, incumbent, runner):
    traces = row["traces"]
    control, first, second = (traces[order][2] for order in (BASE, incumbent, runner))
    if second[-1] - control[-1] < MARGIN or first[-1] - second[-1] >= MARGIN:
        return None
    if min(*first[3:5], *second[3:5]) <= 0:
        return None
    leading, following = (models.after.encode(traces[order][:3])[1:] for order in (incumbent, runner))
    kinds = [int(runner[0] == kind) - int(incumbent[0] == kind) for kind in KINDS]
    score_gap = (first[-1] - second[-1]) / MARGIN
    features = np.concatenate(([1, score_gap], kinds, leading, following - leading))
    improves_long = traces[runner][3][-1] - traces[incumbent][3][-1] >= MARGIN
    gain = row["points"][runner] - row["points"][incumbent]
    return features, gain, gain if improves_long else 0.0, improves_long


def samples(rows):
    output = []
    for i, row in enumerate(rows):
        order = sorted((a for a in row["traces"] if a != BASE), key=lambda a: (-row["traces"][a][2][-1], a))
        pairs = [example for first, second in combinations(order, 2) if (example := candidate(row, first, second))]
        for features, gain, recheck, _ in pairs:
            output.append((i, features, gain, recheck, 1 / len(pairs)))
    return output


def fit(rows):
    entries = samples(rows)
    if not entries:
        raise ValueError("No unresolved close forecast pairs in the source games")
    positions, vectors, gains, rechecks, mass = zip(*entries, strict=True)
    groups = np.asarray([row["seed"] % 4 for row in rows])
    masks = np.asarray([np.ones(len(rows), dtype=bool), *(groups != key for key in range(4))])
    weights = masks[:, positions] * mass
    inputs = np.asarray(vectors)
    penalty = np.diag([2] * 6 + [8] * 42)
    banks, timing = forecast.shortlist.fit([(inputs, weights, np.asarray(target), penalty) for target in (gains, rechecks)], True)
    return list(zip(*banks, strict=True)), dict(**timing, comparisons=len(entries), informative=sum(gain != 0 for gain in gains),
                                               useful_rechecks=sum(gain > 0 for gain in rechecks),
                                               harmful_rechecks=sum(gain < 0 for gain in rechecks))


def evaluate(row, weights):
    short = {a: trace[:3] for a, trace in row["traces"].items()}
    long = {a: trace[3:4] for a, trace in row["traces"].items()}
    decisions = {}
    for name, actions in row["slates"].items():
        offered = tuple(map(tuple, actions))
        original = forecast.select_action(offered, short, long) or BASE
        chosen = dict.fromkeys(MODES, original)
        used = dict.fromkeys(MODES, False)
        if len(offered) >= 2 and forecast.trajectory.heuristic_choice(offered, short) is not None:
            runner = min((a for a in offered if a != original), key=lambda a: (-short[a][-1][-1], a))
            example = candidate(row, original, runner)
            if example is not None:
                features, _, _, switch = example
                estimate, recheck = [float(features @ head / forecast.phase.WEIGHT_SCALE) for head in weights]
                used["near-tie"] = True
                used["learned-recheck"] = recheck >= RECHECK_MARGIN
                if switch:
                    chosen["near-tie"] = runner
                    if used["learned-recheck"]:
                        chosen["learned-recheck"] = runner
                if estimate >= SWITCH_MARGIN:
                    chosen["learned-switch"] = runner
        decisions[name] = dict(points={mode: row["points"][action] for mode, action in chosen.items()}, rechecked=used,
                               chosen=chosen)
    return dict(seed=row["seed"], family=row["family"], deployment=row["deployment"], opponent=row["opponent"],
                mixed=row["mixed"], side=row["side"], slates=decisions)


def summary(rows):
    result = {}
    for slate in rows[0]["slates"]:
        samples = [row["slates"][slate] for row in rows]
        result[slate] = {mode: dict(points=mean(row["points"][mode] for row in samples),
                                   improved=sum(row["points"][mode] > row["points"]["heuristic"] for row in samples),
                                   regressed=sum(row["points"][mode] < row["points"]["heuristic"] for row in samples),
                                   rechecked=sum(row["rechecked"][mode] for row in samples)) for mode in MODES}
    return result


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen near-tie learning assets differ from the request")
    history = list(load(models.HISTORY, telemetry=True))
    fresh = list(load(models.FRESH, telemetry=True))
    old_seeds = {row["seed"] for row in history}
    old = [row for key in ("conflicts", "ridge") for row in load(ASSETS[key], telemetry=False)
           if row["seed"] not in old_seeds]
    assert not {row["seed"] for row in (*history, *old)}.intersection(row["seed"] for row in fresh)
    fitted, timing = fit([*history, *old])
    held = [evaluate(row, fitted[1 + row["seed"] % 4]) for row in history]
    transfer = [evaluate(row, fitted[0]) for row in fresh]
    result = dict(assets=frozen, training=len(history)+len(old), weights=fitted[0], timing=timing,
                  switch_margin=SWITCH_MARGIN, recheck_margin=RECHECK_MARGIN, reports={
                      "seed-group": summary(held), "fresh": summary(transfer)},
                  changed=[row for row in transfer if any(len(set(item["points"].values())) > 1 for item in row["slates"].values())])
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    primary = result["reports"]["fresh"]["ridge-slate"]
    print(json.dumps({"learned_recheck_points": primary["learned-recheck"]["points"], "fresh": primary, "timing": timing}),
          flush=True)


if __name__ == "__main__":
    main()
