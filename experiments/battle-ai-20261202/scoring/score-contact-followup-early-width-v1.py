"""Fit two long follow-up finalists after a wider 40-tick screen."""

import json
import os
import sys
from importlib import import_module
from itertools import combinations
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
transfer = import_module("score-contact-followup-actor-transfer-v1")
actor, replay, long, BASE = transfer.actor, transfer.replay, transfer.long, transfer.BASE
progressive, extension, audit = transfer.progressive, transfer.extension, transfer.audit
expanded, phases = replay.ridge.expanded, replay.phases
SOURCE = actor.SOURCE
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "actor_fit": actor.ASSETS["scorer"],
          "selection": actor.ASSETS["selection"], "features": actor.ASSETS["features"],
          "gate": actor.ASSETS["gate"], "solver": actor.ASSETS["solver"], "audit": actor.ASSETS["audit"],
          "prior": expanded.PRIOR, "nomination": Path(expanded.__file__).resolve(), **replay.SOURCES}
OUTPUT = "contact-followup-early-width-index.json"
MODES = ("fixed-160-2", "early-fixed", "early-outcome", "early-actor-outcome", "early-margin", "early-actor-margin")
SCREEN = 40
LIMIT = 1120


def snapshots():
    for case in json.loads(SOURCE.read_bytes())["cases"]:
        measured = long.read_verified(SOURCE.parent / case["table"], case["sha256"])
        for side in phases.SIDES:
            yield case, side, measured[side]


def load():
    prior = list(map(int, expanded.PRIOR.read_text(encoding="ascii").strip().split(",")))
    for row, (case, side, rows) in zip(actor.read_states(), snapshots(), strict=True):
        assert row["side"] == side and all(row[k] == case[k] for k in phases.KEYS)
        yield dict(row, **prepare(row, rows, prior))


def screen(root, routes, candidates):
    if not candidates or extension.resolved(root["trace"][0]) == 1:
        return []
    eligible = [a for a in candidates if progressive.eligible(root, routes[a], 0)]
    return sorted(eligible, key=lambda a: (-(extension.resolved(routes[a]["trace"][0]) == 1),
                                           -extension.margin(root, routes[a], 0), a))


def forecast(root, routes, candidates, finalists):
    if not candidates:
        return BASE, [0] * 5
    r40 = root["trace"][0]
    choice = progressive.pick(root, routes, finalists)
    if extension.resolved(r40) == 1:
        return choice, [r40[0], 0, 0, 0, 0]
    r_ticks = root["trace"][3][0] if finalists else r40[0]
    a_ticks = sum(routes[a]["trace"][3 if a in finalists else 0][0] for a in candidates)
    assert r_ticks + a_ticks <= LIMIT
    return choice, [r_ticks, 0, a_ticks, 0, len(candidates)]


def early_aggregate(root, route):
    r, a = root["trace"][0], route["trace"][0]
    r_detail, a_detail = root["telemetry"][0], route["telemetry"][0]
    score = actor.bounded(extension.margin(root, route, 0), 250)
    return np.concatenate(([score], np.asarray(route["static"]) / actor.fit.model.SCALE,
                           actor.fit.old_fit.observation(r, a), a_detail - r_detail))


def early_actor(root, frames, roles):
    # One snapshot and its matched continuation are available at 40 ticks.
    measured = (0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 12, 13, 16, 17, 18, 20, 22, 23, 24)
    observations = []
    for unit in roles:
        if unit < 0:
            observations.extend([0] * (len(measured) + 1))
            continue
        comparison = actor.actor_vector(frames[unit], frames[unit], root[unit], root[unit])
        observations.extend([1, *(comparison[i] for i in measured)])
    return np.asarray(observations)


def early_features(root, routes, rows, ranked):
    root_frames = replay.decode(rows[BASE], BASE)[1][0]
    aggregate, actors = {}, {}
    for action in ranked:
        roles, frames = replay.decode(rows[action], action)
        aggregate[action] = early_aggregate(root, routes[action])
        actors[action] = early_actor(root_frames, frames[0], roles)
    return aggregate, actors


def prepare(row, rows, prior):
    root, routes, points = row["root"], row["routes"], row["points"]
    fixed = tuple(sorted(a for a in routes if a[0] == 1)[:3])
    candidates = (*fixed, *expanded.propose(rows, fixed, prior).values())
    assert len(candidates) <= 6 and len(set(candidates)) == len(candidates)
    ranks = screen(root, routes, candidates)
    reference = progressive.decide({"root": root, "routes": {a: routes[a] for a in fixed}}, 2, 2, (), False)
    base = forecast(root, routes, candidates, ranks[:2])
    oracle = max(points[progressive.pick(root, routes, shortlist)]
                 for n in range(3) for shortlist in combinations(ranks, n))
    choices = {}
    if len(ranks) > 2:
        first, second = ranks[:2]
        aggregate, actors = early_features(root, routes, rows, ranks[1:])
        terminal = extension.resolved(routes[second]["trace"][0]) == 1
        for action in ranks[2:]:
            if terminal and extension.resolved(routes[action]["trace"][0]) != 1:
                continue
            played, work = forecast(root, routes, candidates, (first, action))
            y = (points[played] - points[base[0]]) / 2
            gap = extension.margin(root, routes[action], 3) - extension.margin(root, routes[second], 3)
            x = np.concatenate(([1], aggregate[action] - aggregate[second]))
            choices[action] = (played, work, y, actor.bounded(gap, 250), x, np.concatenate((x, actors[action] - actors[second])))
    return dict(reference=reference, early=(base[0], base[1], ranks[:2]), choices=choices, oracle=oracle,
                candidates=len(candidates))


def train(rows):
    folds = {"full": [True] * len(rows), "broad": [r["dataset"] == "broad" for r in rows]}
    for group in range(4):
        folds[f"broad/{group}"] = [r["dataset"] == "broad"
                                   and (r["cohort"] != "current" or r["seed"] % 4 != group) for r in rows]
    for seed in sorted({r["seed"] for r in rows if r["dataset"] == "ridge"}):
        folds[f"ridge/{seed}"] = [r["seed"] != seed for r in rows]
    samples = [(i, *option[2:], 1 / len(row["choices"])) for i, row in enumerate(rows)
               for option in row["choices"].values()]
    owners, outcome, margin, aggregate, actors, mass = zip(*samples, strict=True)
    outcome, margin = np.asarray(outcome), np.asarray(margin)
    weights = np.asarray(list(folds.values()))[:, owners] * mass
    batches = []
    for target in (np.where(outcome < 0, 1.5 * outcome, outcome), margin):
        for features in (aggregate, actors):
            x = np.asarray(features)
            reg = np.eye(x.shape[1]) * 12
            reg[0, 0] = 4
            batches.append((x, weights, target, reg))
    bank, timing = actor.fit.model.forecast.shortlist.fit(batches, True)
    return {name: tuple(head[i] for head in bank) for i, name in enumerate(folds)}, dict(
        timing=timing, examples=len(outcome), improve=int((outcome > 0).sum()), harm=int((outcome < 0).sum()))


def evaluate(row, weights):
    arms = [row["reference"], row["early"]]
    choices = row["choices"]
    scale = actor.fit.model.forecast.phase.WEIGHT_SCALE
    for i, coefficients in enumerate(weights):
        values = {a: d[4 + i % 2] @ coefficients / scale for a, d in choices.items()}
        key = min(values, key=lambda a: (-values[a], a), default=None)
        if key is not None and values[key] >= actor.SWAP_THRESHOLD:
            selected, work = choices[key][:2]
            arms.append((selected, work, [row["early"][2][0], key]))
        else:
            arms.append(arms[1])
    return dict(side=row["side"], outcomes=[row["points"][a] for a, _, _ in arms],
                actions=[a for a, _, _ in arms], work=[w for _, w, _ in arms],
                finalists=[actions for _, _, actions in arms])


def assess(rows, banks, fold):
    cases = {}
    for row in rows:
        key = row["seed"], row["opponent"]
        case = cases.setdefault(key, {**{k: row[k] for k in phases.KEYS}, "states": []})
        case["states"].append(evaluate(row, banks[fold(row)]))
    cases = list(cases.values())
    audit.normalize(cases, MODES)
    comparisons = {f"{arm}/{control}": audit.compare(cases, arm, control, MODES)
                   for arm, control in ([(name, MODES[0]) for name in MODES[1:]]
                                        + [(name, MODES[1]) for name in MODES[2:]])}
    audit.adjust_holm(comparisons)
    states = [r for case in cases for r in case["states"]]
    return dict(games=len(states), points={name: mean((row["outcomes"][i] + 1) / 2 for row in states)
                                          for i, name in enumerate(MODES)},
                ticks={name: sum(sum(row["work"][i][:3]) for row in states) for i, name in enumerate(MODES)},
                candidates=sum(r["candidates"] for r in rows),
                oracle=mean((r["oracle"] + 1) / 2 for r in rows),
                comparisons=comparisons, cases=cases)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen early width training inputs differ from the request")
    rows = list(load())
    banks, timing = train(rows)
    broad = [row for row in rows if row["cohort"] == "current"]
    ridge = [row for row in rows if row["dataset"] == "ridge"]
    reports = {"broad_seed": assess(broad, banks, lambda r: f"broad/{r['seed'] % 4}"),
               "ridge_seed": assess(ridge, banks, lambda r: f"ridge/{r['seed']}"),
               "ridge_transfer": assess(ridge, banks, lambda _: "broad")}
    result = dict(assets=frozen, modes=MODES, reports=reports, timing=timing, budget=LIMIT, screen=SCREEN,
                  weights={"full": banks["full"], "broad": banks["broad"]})
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["ridge_seed"]["points"]["early-actor-margin"],
                      "points": {k: v["points"] for k, v in reports.items()}, "timing": timing}))


if __name__ == "__main__":
    main()
