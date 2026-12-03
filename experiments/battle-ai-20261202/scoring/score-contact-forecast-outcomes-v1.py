"""Learn to choose an RTS order after the existing forecasts are available."""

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
conflict = import_module("score-contact-slate-conflict-labels-v1")
audit = import_module("score-contact-forecast-transfer-summary-v1")
slate, swap, forecast, paired = conflict.slate, conflict.swap, conflict.forecast, conflict.paired
LABELS = conflict.RUNS / "rts-vox-contact-slate-conflict-v1/nodes/node_0" / conflict.OUTPUT
ASSETS = {**slate.ASSETS, "scorer": Path(__file__).resolve(), "conflict": Path(conflict.__file__).resolve(),
          "audit-pairing": Path(audit.__file__).resolve(), "slate": Path(slate.__file__).resolve(),
          "previous_fit": conflict.ASSETS["fit"], "conflicts": LABELS,
          "fitting": Path(forecast.shortlist.__file__).resolve(), "selection": Path(forecast.__file__).resolve()}
OUTPUT = "contact-forecast-outcomes-index.json"
SCALE = forecast.phase.WEIGHT_SCALE
BASE = paired.BASE
WIDTH = 22
MARGIN = 0.20
MODELS = ("absolute", "paired")
MODES = ("heuristic", "terminal-rule", *MODELS, "paired-guard")


def encode(trace):
    features = [1.0]
    for win, own_alive, opp_alive, own_armed, opp_armed, own_damage, opp_damage, score in trace:
        features.extend((win, (own_alive - opp_alive) / 4, own_armed / 4, opp_armed / 4,
                         own_damage, opp_damage, max(-1, min(1, score / 800))))
    assert len(features) == WIDTH
    return np.asarray(features)


def terminal(trace):
    win, _, _, own_armed, opp_armed, *_ = trace[-1]
    return win if min(own_armed, opp_armed) == 0 else None


def build(state, prior, ridge):
    example = slate.build_example(state, prior)
    ordinary = tuple(sorted(forecast.cascade.ml_rank(state.ordinary, prior, slate.LIMIT)))
    fixed = tuple(forecast.cascade.fixed_rank(state.ordinary, slate.LIMIT))
    learned = conflict.rank_model(example, ridge, ordinary)
    lists = dict(zip(("fixed-three", "ordinary-three", "ridge-slate"), (fixed, ordinary, learned), strict=True))
    controls = {name: forecast.select_action(orders, state.short, state.long) or BASE for name, orders in lists.items()}
    features = {}
    stopped = {}
    for key in {BASE, *fixed, *ordinary, *learned}:
        trace = state.short[key]
        known = terminal(trace)
        if known is not None:
            assert known == 2 * state.points[key] - 1
            stopped[key] = known
        else:
            features[key] = encode(trace)
    return state, lists, controls, features, stopped


def fit(rows, folds):
    absolute, preferences = [], []
    for i, (state, lists, _, features, _) in enumerate(rows):
        if not features:
            continue
        pairs = set()
        for orders in lists.values():
            pairs.update(combinations(sorted(set((BASE, *orders)).intersection(features)), 2))
        for order, inputs in sorted(features.items()):
            absolute.append((i, inputs, 2 * state.points[order] - 1, 1 / len(features)))
        for left, right in sorted(pairs):
            preferences.append((i, features[left] - features[right],
                                2 * (state.points[left] - state.points[right]), 1 / len(pairs)))

    def batch(examples):
        positions, features, results, mass = zip(*examples, strict=True)
        weights = np.asarray(list(folds.values()))[:, positions] * mass
        return np.asarray(features), weights, np.asarray(results), np.diag([1] + [4] * (WIDTH - 1))

    absolute_fit = batch(absolute)
    # Absolute labels anchor the predicted WDL scale. Pair differences emphasize ordering within one game.
    paired_fit = batch([(i, x, y, w / 2) for i, x, y, w in absolute] + preferences)
    weights, timing = forecast.shortlist.fit([absolute_fit, paired_fit], True)
    return list(zip(*weights, strict=True)), dict(**timing, unresolved_orders=len(absolute),
                                                 unresolved_pairs=len(preferences))


def terminal_rule(orders, incumbent, state, stopped):
    wins = [order for order in orders if stopped.get(order) == 1]
    if wins and incumbent not in wins:
        return min(wins)
    if stopped.get(incumbent) == -1:
        safer = [order for order in orders if stopped.get(order) != -1]
        if safer:
            return min(safer, key=lambda a: (-(stopped.get(a) == 0), -state.short[a][-1][-1], a))
    return incumbent


def score(row, weights):
    state, lists, controls, features, stopped = row
    values = [{**stopped, **{key: float(np.clip(vector @ coefficients / SCALE, -1, 1))
                             for key, vector in features.items()}} for coefficients in weights]
    result = {}
    for name, candidates in lists.items():
        orders = (BASE, *candidates)
        incumbent = controls[name]
        exact = terminal_rule(orders, incumbent, state, stopped)
        choices = {"heuristic": incumbent, "terminal-rule": exact}
        for mode, estimated in zip(MODELS, values, strict=True):
            choices[mode] = min(orders, key=lambda order: (-estimated[order], order != exact, order))
        paired_choice = choices["paired"]
        choices["paired-guard"] = paired_choice if values[1][paired_choice] - values[1][exact] >= MARGIN else exact
        result[name] = dict(choices=choices, policies={mode: state.points[order] for mode, order in choices.items()},
                            oracle=max(state.points[order] for order in orders))
    return dict(seed=state.seed, family=state.family, deployment=state.deployment, opponent=state.opponent,
                side=state.side, slates=result)


def report(rows, *, paired_tests=False):
    outcomes = {}
    for name in rows[0]["slates"]:
        scoped = [dict(row, **row["slates"][name]) for row in rows]
        cohort = swap.with_strata([dict(row, policies={"fixed-three": row["policies"]["heuristic"], **row["policies"]})
                                  for row in scoped])
        for subset in (cohort, *(row for groups in cohort["strata"].values() for row in groups.values())):
            subset["policies"].pop("fixed-three")
        for mode in MODES[1:]:
            cohort["policies"][mode]["changes"] = sum(row["choices"][mode] != row["choices"]["heuristic"]
                                                      for row in scoped)
        if paired_tests:
            games = defaultdict(list)
            for row in scoped:
                scope = row["seed"], row["family"], row["deployment"], row["opponent"]
                games[scope].append(dict(outcomes=[int(2 * row["policies"][mode] - 1) for mode in MODES]))
            cases = [dict(seed=seed, family=family, deployment=deployment, opponent=opponent, states=members)
                     for (seed, family, deployment, opponent), members in games.items()]
            assert all(len(case["states"]) == 2 for case in cases)
            cohort["matched"] = {f"{mode}/{base}": audit.paired(cases, mode, base, MODES)
                                 for mode in MODES[1:] for base in ("heuristic", "terminal-rule") if mode != base}
            cohort["gap_remaining"] = {mode: mean(row["oracle"] - row["policies"][mode] for row in scoped)
                                       for mode in MODES}
        outcomes[name] = cohort
    return outcomes


def datasets():
    history, difficult = swap.read_battles()
    document = json.loads(LABELS.read_bytes())
    cohorts = {case["seed"]: case["cohort"] for case in document["cases"]}
    later = swap.paired_battles(LABELS, "recent")
    diagnostic = [state for state in later if cohorts[state.seed] == "diagnostic"]
    fresh = [state for state in later if cohorts[state.seed] == "fresh"]
    assert len(diagnostic) == len(fresh) == 40
    seed_groups = [{state.seed for state in group} for group in (history, difficult, diagnostic, fresh)]
    assert all(not left.intersection(right) for left, right in combinations(seed_groups, 2))
    return [*history, *diagnostic], difficult, fresh


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen forecast outcome assets differ from the request")
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    ridge = json.loads(ASSETS["previous_fit"].read_bytes())["weights"]["ridge-slate"]
    training, difficult, fresh = datasets()
    rows = [build(state, prior, ridge) for state in training]
    folds = forecast.trajectory.fitting_folds(training)
    groups = np.asarray([state.seed % 4 for state in training])
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    weights, timing = fit(rows, folds)
    held = defaultdict(list)
    for (fold, mask), fitted in zip(folds.items(), weights, strict=True):
        split, _, label = fold.partition("/")
        if label:
            held[split].extend(score(row, fitted) for row, seen in zip(rows, mask, strict=True) if not seen)
    reports = {split: report(result) for split, result in held.items()}
    fresh_results = [score(build(state, prior, ridge), weights[0]) for state in fresh]
    reports["fresh"] = report(fresh_results, paired_tests=True)
    reports["difficult"] = report([score(build(state, prior, ridge), weights[0]) for state in difficult],
                                 paired_tests=True)
    reference = json.loads(LABELS.read_bytes())["reports"]["fresh"]["summary"]["points"]
    for slate_name, cohort in reports["fresh"].items():
        assert cohort["policies"]["heuristic"]["points"] == reference[slate_name]
    result = dict(assets=frozen, training=len(training), difficult=len(difficult), fresh=len(fresh), margin=MARGIN,
                  weights=dict(zip(MODELS, weights[0], strict=True)), timing=timing, reports=reports,
                  fresh_changes=[row for row in fresh_results if any(
                      len(set(result["choices"].values())) > 1 for result in row["slates"].values())])
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    winner = reports["fresh"]["ridge-slate"]["policies"]
    print(json.dumps({"fresh_guard_points": winner["paired-guard"]["points"], "fresh": winner, "timing": timing}),
          flush=True)


if __name__ == "__main__":
    main()
